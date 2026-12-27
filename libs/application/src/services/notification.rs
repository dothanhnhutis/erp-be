use std::collections::HashSet;

use domain::{
    entities::{
        notification::{NotificationEntity, NotificationEvent, NotificationType, Severity},
        payable::{DUE_SOON_DAYS, DueDigest, DueGroup, PayableInvoice},
        stock::{DatePrecision, PartialDate},
        stock_alert::AlertDigest,
        vendor_payment::PaymentMethod,
        warehouse::BinType,
    },
    outbox::{CreateNotificationJob, RecallNotificationsJob},
    repositories::notification::{
        DeliveryProblemFacts, NewNotification, NotificationCreated, NotificationDispatchRepo,
        NotificationFacts, NotificationPublisher, NotificationRepo, OrderSummary,
        PaymentPendingFacts, PendingEmails, PendingLot, ReceiptPendingFacts, RetestLot,
    },
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    authz::Actor,
    dto::{
        notification::{
            MarkAllReadResponse, NotificationListQuery, NotificationPreferenceResponse,
            NotificationResponse, UnreadCountResponse, UpdateNotificationPreferencesRequest,
        },
        pagination::Page,
    },
    errors::AppError,
    services::production::production_type_label,
};

pub const NOTIFICATION_NOT_FOUND: &str = "Thông báo không tồn tại";
pub const DUPLICATE_PREFERENCE: &str = "Mỗi loại thông báo chỉ được gửi một lần";
pub const NOT_A_USER: &str = "Chỉ người dùng đăng nhập mới có hộp thư thông báo";

pub const BACKLOG_LIMIT: usize = 50;
const MAX_LISTED_LOTS: usize = 20;
const TITLE_MAX_CHARS: usize = 200;
const BODY_MAX_CHARS: usize = 1000;

fn truncate(s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

fn doc_label(entity: NotificationEntity) -> &'static str {
    match entity {
        NotificationEntity::GoodsReceipt => "phiếu nhập",
        NotificationEntity::StockOpening => "phiếu tồn đầu kỳ",
        NotificationEntity::PurchaseOrder => "phiếu mua hàng",
        NotificationEntity::StockCount => "phiếu kiểm kê",
        NotificationEntity::Lot => "lô",
        NotificationEntity::InventoryPeriod => "kỳ kho",
        NotificationEntity::StockAlert => "cảnh báo kho",
        NotificationEntity::Bom => "công thức",
        NotificationEntity::ProductionOrder => "lệnh sản xuất",
        NotificationEntity::VendorInvoice => "hoá đơn NCC",
        NotificationEntity::VendorPayment => "phiếu chi NCC",
        NotificationEntity::Payable => "công nợ NCC",
        NotificationEntity::CustomerReceipt => "phiếu thu khách hàng",
        NotificationEntity::StockIssue => "phiếu xuất kho",
        NotificationEntity::ItemSpec => "tiêu chuẩn",
        NotificationEntity::LotTestReport => "phiếu kiểm nghiệm",
        NotificationEntity::BatchRecord => "hồ sơ lô sản xuất",
        NotificationEntity::Deviation => "sai lệch",
        NotificationEntity::Complaint => "khiếu nại",
        NotificationEntity::ControlledDocument => "tài liệu kiểm soát",
        NotificationEntity::InternalAudit => "đợt tự kiểm tra",
        NotificationEntity::Training => "hồ sơ đào tạo",
    }
}

fn order_lines(o: &OrderSummary) -> String {
    format!(
        "Lệnh {} ({}): {} – {}\nLượng: {} {}, số lô ra {}\nKế hoạch: {} – {}",
        o.order_number,
        production_type_label(o.production_type),
        o.item_code,
        o.item_name,
        o.planned_qty,
        o.uom_code,
        o.batch_no,
        o.planned_start.format("%d/%m/%Y"),
        o.planned_end.format("%d/%m/%Y"),
    )
}

const MAX_LISTED_SHORTAGES: usize = 15;

fn partial_date_vn(d: PartialDate) -> String {
    match d.precision() {
        DatePrecision::Day => d.date().format("%d/%m/%Y").to_string(),
        DatePrecision::Month => d.date().format("%m/%Y").to_string(),
    }
}

fn days_left_vn(days: i32) -> String {
    match days {
        0 => "hôm nay".to_owned(),
        d if d > 0 => format!("còn {d} ngày"),
        d => format!("quá {} ngày", -d),
    }
}

const DIGEST_GROUP_MAX_CHARS: usize = 240;

fn digest_group(out: &mut String, header: String, lines: Vec<String>, total: u64, unit: &str) {
    if total == 0 {
        return;
    }
    let mut group = header;
    let mut listed = 0u64;
    for line in lines {
        if group.chars().count() + line.chars().count() + 1 > DIGEST_GROUP_MAX_CHARS - 25 {
            break;
        }
        group.push('\n');
        group.push_str(&line);
        listed += 1;
    }
    if listed < total {
        group.push_str(&format!("\n… và {} {unit} khác.", total - listed));
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&group);
}

fn alert_digest(d: &AlertDigest) -> (String, String) {
    let c = d.counts;
    let parts: Vec<String> = [
        (c.expired, "lô hết hạn"),
        (c.expiring, "lô sắp hết hạn"),
        (c.retest_due, "lô cần kiểm lại"),
        (c.low_stock, "hàng dưới tồn tối thiểu"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    let title = format!(
        "Cảnh báo kho {}: {}",
        d.date.format("%d/%m/%Y"),
        parts.join(", ")
    );

    let lot = |item_code: &str, item_name: &str, lot_code: &str| {
        format!("- {lot_code} · {item_code} – {item_name}")
    };
    let mut body = String::new();
    digest_group(
        &mut body,
        format!(
            "Đã hết hạn ({} lô), cần QC quyết định huỷ / trả:",
            c.expired
        ),
        d.expired
            .iter()
            .map(|e| {
                format!(
                    "{}: hạn {}, tồn {} {}",
                    lot(&e.item.code, &e.item.name, &e.lot.lot_code),
                    e.lot.expiry.map(partial_date_vn).unwrap_or_default(),
                    e.qty_base.normalize(),
                    e.item.base_uom_code
                )
            })
            .collect(),
        c.expired,
        "lô",
    );
    digest_group(
        &mut body,
        format!("Sắp hết hạn ({} lô):", c.expiring),
        d.expiring
            .iter()
            .map(|e| {
                format!(
                    "{}: hạn {} ({}), tồn {} {}",
                    lot(&e.item.code, &e.item.name, &e.lot.lot_code),
                    e.lot.expiry.map(partial_date_vn).unwrap_or_default(),
                    days_left_vn(e.days_left),
                    e.qty_base.normalize(),
                    e.item.base_uom_code
                )
            })
            .collect(),
        c.expiring,
        "lô",
    );
    digest_group(
        &mut body,
        format!("Đến ngày kiểm lại ({} lô):", c.retest_due),
        d.retest_due
            .iter()
            .map(|r| {
                format!(
                    "{}: kiểm lại {} ({})",
                    lot(&r.item.code, &r.item.name, &r.lot.lot_code),
                    r.retest_date.format("%d/%m/%Y"),
                    days_left_vn(r.days_left)
                )
            })
            .collect(),
        c.retest_due,
        "lô",
    );
    digest_group(
        &mut body,
        format!("Dưới tồn tối thiểu ({} hàng):", c.low_stock),
        d.low_stock
            .iter()
            .map(|l| {
                format!(
                    "- {} – {}: có {} / tối thiểu {} {}, gợi ý đặt {}",
                    l.item.code,
                    l.item.name,
                    l.available_qty_base().normalize(),
                    l.min_stock_qty_base.normalize(),
                    l.item.base_uom_code,
                    l.suggested_order_qty_base().normalize()
                )
            })
            .collect(),
        c.low_stock,
        "hàng",
    );
    (title, body)
}

fn due_digest(d: &DueDigest) -> (String, String) {
    let parts: Vec<String> = [
        (d.overdue.count, "quá hạn"),
        (d.due_soon.count, "sắp đến hạn"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} hoá đơn {what}"))
    .collect();
    let title = format!(
        "Công nợ NCC {}: {}",
        d.date.format("%d/%m/%Y"),
        parts.join(", ")
    );
    let totals = |g: &DueGroup| {
        g.totals
            .iter()
            .map(|(currency, sum)| format!("{} {}", sum.normalize(), currency.as_str()))
            .collect::<Vec<_>>()
            .join(" và ")
    };
    let line = |i: &PayableInvoice| {
        let due = i
            .due_date
            .map(|due| {
                let days = (due - d.date).num_days() as i32;
                format!("hạn {} ({})", due.format("%d/%m/%Y"), days_left_vn(days))
            })
            .unwrap_or_default();
        format!(
            "- {} · {} – {}: {due}, còn nợ {} {}",
            i.invoice_number,
            i.vendor.code,
            i.vendor.name,
            i.outstanding_amount.normalize(),
            i.currency.as_str()
        )
    };
    let mut body = String::new();
    for (header, group) in [
        ("Quá hạn".to_owned(), &d.overdue),
        (format!("Đến hạn trong {DUE_SOON_DAYS} ngày"), &d.due_soon),
    ] {
        digest_group(
            &mut body,
            format!(
                "{header} ({} hoá đơn, còn nợ {}):",
                group.count,
                totals(group)
            ),
            group.invoices.iter().map(line).collect(),
            group.count,
            "hoá đơn",
        );
    }
    (title, body)
}

fn payment_pending(f: &PaymentPendingFacts) -> (String, String) {
    let currency = f.currency.as_str();
    let method = method_label(f.method);
    let mut body = format!(
        "NCC: {} – {}\nSố tiền: {} {currency} ({method}), ngày chi {}\nPhân bổ: ",
        f.vendor_code,
        f.vendor_name,
        f.amount.normalize(),
        f.payment_date.format("%d/%m/%Y"),
    );
    let advance = (f.amount - f.allocated_amount).normalize();
    body.push_str(&match (f.invoice_count, advance.is_zero()) {
        (0, _) => "chưa vào hoá đơn nào (trả trước)".to_owned(),
        (n, true) => format!("đủ vào {n} hoá đơn"),
        (n, false) => format!(
            "{} {currency} vào {n} hoá đơn, trả trước {advance} {currency}",
            f.allocated_amount.normalize()
        ),
    });
    if let Some(user) = &f.submitted_by {
        body.push_str(&format!("\nNgười gửi duyệt: {user}"));
    }
    (format!("Phiếu chi {} chờ duyệt", f.payment_number), body)
}

fn method_label(method: PaymentMethod) -> &'static str {
    match method {
        PaymentMethod::Cash => "tiền mặt",
        PaymentMethod::BankTransfer => "chuyển khoản",
    }
}

fn delivery_problem(f: &DeliveryProblemFacts) -> (String, String) {
    let vn = chrono::FixedOffset::east_opt(7 * 3600).expect("UTC+7");
    let mut body = String::new();
    if let Some(customer) = &f.customer {
        body.push_str(&format!("Khách hàng: {customer}\n"));
    }
    if let Some(so) = &f.so_number {
        body.push_str(&format!("Đơn bán: {so}\n"));
    }
    body.push_str(&format!("Người nhận: {}", f.receiver_name));
    if let Some(phone) = &f.receiver_phone {
        body.push_str(&format!(" – {phone}"));
    }
    body.push_str(&format!(
        "\nLúc: {}\nVấn đề: {}",
        f.confirmed_at.with_timezone(&vn).format("%H:%M %d/%m/%Y"),
        f.note
    ));
    (
        format!(
            "Khách báo có vấn đề khi nhận hàng – phiếu xuất {}",
            f.issue_number
        ),
        body,
    )
}

fn receipt_pending(f: &ReceiptPendingFacts) -> (String, String) {
    let currency = f.currency.as_str();
    let mut body = format!(
        "Khách hàng: {} – {}\nSố tiền: {} {currency} ({}), ngày thu {}\nPhân bổ: ",
        f.customer_code,
        f.customer_name,
        f.amount.normalize(),
        method_label(f.method),
        f.receipt_date.format("%d/%m/%Y"),
    );
    let advance = (f.amount - f.allocated_amount).normalize();
    body.push_str(&match (f.invoice_count, advance.is_zero()) {
        (0, _) => "chưa vào hoá đơn nào (khách trả trước)".to_owned(),
        (n, true) => format!("đủ vào {n} hoá đơn"),
        (n, false) => format!(
            "{} {currency} vào {n} hoá đơn, khách trả trước {advance} {currency}",
            f.allocated_amount.normalize()
        ),
    });
    if let Some(user) = &f.submitted_by {
        body.push_str(&format!("\nNgười gửi duyệt: {user}"));
    }
    (format!("Phiếu thu {} chờ duyệt", f.receipt_number), body)
}

fn lot_lines(lots: &[PendingLot]) -> String {
    const HEADER: &str = "Các lô đang ở khu tạm trữ, chờ QC duyệt:";
    const RESERVE: usize = 40;
    let mut body = HEADER.to_owned();
    let mut listed = 0;
    for lot in lots.iter().take(MAX_LISTED_LOTS) {
        let line = format!(
            "\n- {} · {} – {}",
            lot.lot_code, lot.item_code, lot.item_name
        );
        if body.chars().count() + line.chars().count() > BODY_MAX_CHARS - RESERVE {
            break;
        }
        body.push_str(&line);
        listed += 1;
    }
    if listed < lots.len() {
        body.push_str(&format!("\n… và {} lô khác.", lots.len() - listed));
    }
    body
}

fn retest_lot_lines(lots: &[RetestLot]) -> (String, usize) {
    const FOOTER: &str = "\nCác lô bị khoá xuất sản xuất / bán cho tới khi QC kết luận; giữ \
                          nguyên vị trí, lấy mẫu bằng phiếu xuất mẫu QC.";
    let reserve = 40 + FOOTER.chars().count();
    let mut body = if lots.iter().any(|l| l.expired) {
        "Đã tới ngày kiểm lại / hết hạn dùng, chuyển sang chờ kiểm nghiệm lại (đánh giá lại lô \
         hết hạn để gia hạn hoặc loại):"
    } else {
        "Đã tới ngày kiểm lại, chuyển sang chờ kiểm nghiệm lại:"
    }
    .to_owned();
    let mut listed = 0;
    for lot in lots.iter().take(MAX_LISTED_LOTS) {
        let line = format!(
            "\n- {} · {} – {} ({} {})",
            lot.lot_code,
            lot.item_code,
            lot.item_name,
            if lot.expired {
                "hết hạn"
            } else {
                "kiểm lại"
            },
            lot.due_date.format("%d/%m/%Y")
        );
        if body.chars().count() + line.chars().count() > BODY_MAX_CHARS - reserve {
            break;
        }
        body.push_str(&line);
        listed += 1;
    }
    if listed < lots.len() {
        body.push_str(&format!("\n… và {} lô khác.", lots.len() - listed));
    }
    body.push_str(FOOTER);
    (body, listed)
}

const MAX_LISTED_BINS: usize = 10;

#[allow(clippy::too_many_arguments)]
fn lot_qc_body(
    kind: NotificationType,
    item: (&str, &str),
    qty: String,
    bins: &[(String, BinType)],
    vendor: Option<&str>,
    source_number: Option<&str>,
    notes: Option<&str>,
) -> String {
    let mut body = format!("Hàng: {} – {}\nTồn hiện có: {qty}", item.0, item.1);
    if !bins.is_empty() {
        let mut listed: Vec<&str> = bins
            .iter()
            .take(MAX_LISTED_BINS)
            .map(|(p, _)| p.as_str())
            .collect::<Vec<_>>();
        let more = bins.len().saturating_sub(MAX_LISTED_BINS);
        let more = (more > 0).then(|| format!("và {more} vị trí khác"));
        listed.extend(more.as_deref());
        body.push_str(&format!("\nĐang ở: {}", listed.join(", ")));
    }
    let needs = |ok: fn(BinType) -> bool| bins.iter().any(|(_, t)| !ok(*t));
    let hint = match kind {
        NotificationType::LotReleased if needs(|t| t != BinType::Temporary) => {
            Some("Cần chuyển sang vị trí bảo quản.")
        }
        NotificationType::LotRejected
            if needs(|t| matches!(t, BinType::Returns | BinType::Disposal)) =>
        {
            Some("Cần chuyển sang khu hàng trả về / loại bỏ, rồi trả NCC hoặc huỷ.")
        }
        NotificationType::LotQcPending if needs(|t| t == BinType::Temporary) => {
            Some("Cần chuyển về khu tạm trữ, không xuất dùng cho tới khi QC kết luận.")
        }
        NotificationType::LotRetestDue => Some(
            "Lô bị khoá xuất sản xuất / bán cho tới khi QC kết luận; giữ nguyên vị trí, lấy mẫu \
             bằng phiếu xuất mẫu QC.",
        ),
        _ => None,
    };
    if let Some(hint) = hint {
        body.push_str(&format!("\n{hint}"));
    }
    if let Some(src) = source_number {
        body.push_str(&format!("\nChứng từ nhập: {src}"));
    }
    if let Some(vendor) = vendor {
        body.push_str(&format!("\nNhà cung cấp: {vendor}"));
    }
    if let Some(notes) = notes {
        let label = match kind {
            NotificationType::LotReleased => "Kết luận QC",
            _ => "Lý do",
        };
        body.push_str(&format!("\n{label}: {notes}"));
    }
    body
}

pub fn render(job: &CreateNotificationJob, facts: &NotificationFacts) -> NewNotification {
    let (title, body, data) = match facts {
        NotificationFacts::LotQcPending { doc_number, lots } => (
            format!(
                "{} lô chờ kiểm nghiệm – {} {doc_number}",
                lots.len(),
                doc_label(job.entity_type)
            ),
            lot_lines(lots),
            json!({
                "doc_number": doc_number,
                "lot_codes": lots
                    .iter()
                    .take(MAX_LISTED_LOTS)
                    .map(|l| l.lot_code.as_str())
                    .collect::<Vec<_>>(),
                "lot_count": lots.len(),
            }),
        ),
        NotificationFacts::PoConfirmed {
            po_number,
            vendor_code,
            vendor_name,
            expected_delivery_date,
            line_count,
        } => {
            let expected = expected_delivery_date
                .map(|d| d.format("%d/%m/%Y").to_string())
                .unwrap_or_else(|| "chưa có".to_owned());
            (
                format!("Phiếu mua hàng {po_number} đã được xác nhận"),
                format!(
                    "Nhà cung cấp: {vendor_code} – {vendor_name}\n\
                     Ngày giao dự kiến: {expected}\n\
                     Số dòng hàng: {line_count}"
                ),
                json!({ "po_number": po_number, "vendor_code": vendor_code }),
            )
        }
        NotificationFacts::LotQc {
            lot_code,
            item_code,
            item_name,
            qty_base,
            base_uom_code,
            bins,
            vendor,
            source_number,
            notes,
        } => {
            let title = match job.kind {
                NotificationType::LotReleased => {
                    format!("Lô {lot_code} ({item_code}) đã được QC duyệt")
                }
                NotificationType::LotRejected => {
                    format!("Lô {lot_code} ({item_code}) không đạt QC")
                }
                NotificationType::LotRetestDue => {
                    format!("Lô {lot_code} ({item_code}) chờ kiểm nghiệm lại")
                }
                _ => format!("Lô {lot_code} ({item_code}) được đưa về chờ kiểm nghiệm"),
            };
            (
                title,
                lot_qc_body(
                    job.kind,
                    (item_code, item_name),
                    format!("{qty_base} {base_uom_code}"),
                    bins,
                    vendor.as_deref(),
                    source_number.as_deref(),
                    notes.as_deref(),
                ),
                json!({ "lot_code": lot_code, "item_code": item_code }),
            )
        }
        NotificationFacts::StockCountCounted {
            count_number,
            scope,
            line_count,
            diff_line_count,
        } => (
            format!("Phiếu kiểm kê {count_number} đã đếm xong"),
            format!(
                "Phạm vi: {scope}\n\
                 Số dòng đã đếm: {line_count} ({diff_line_count} dòng lệch so với sổ)\n\
                 Phiếu đang chờ ghi sổ."
            ),
            json!({ "count_number": count_number }),
        ),
        NotificationFacts::InventoryPeriodReopened {
            period,
            reason,
            still_open,
        } => {
            let next = if *still_open {
                "Bút toán có ngày trong kỳ này lại ghi được; số liệu nhập – xuất – tồn của kỳ \
                 có thể thay đổi. Khoá lại kỳ sau khi điều chỉnh xong."
            } else {
                "Kỳ đã được khoá lại."
            };
            (
                format!("Kỳ kho {} đã được mở lại", period.label()),
                format!("Lý do: {reason}\n{next}"),
                json!({ "period": period }),
            )
        }
        NotificationFacts::QualityPendingReview { name, body } => (
            format!("{name} chờ duyệt"),
            body.clone(),
            json!({ "name": name }),
        ),
        NotificationFacts::BomPendingApproval {
            item_code,
            item_name,
            version,
            production_type,
            effective_from,
            line_count,
        } => (
            format!("Công thức {item_code} v{version} chờ duyệt"),
            format!(
                "Hàng ra: {item_code} – {item_name}\n\
                 Loại: {}\n\
                 Hiệu lực từ: {}\n\
                 Số dòng thành phần: {line_count}",
                production_type_label(*production_type),
                effective_from.format("%d/%m/%Y"),
            ),
            json!({ "item_code": item_code, "version": version }),
        ),
        NotificationFacts::ProductionOrderReleased(o) => (
            format!(
                "Lệnh sản xuất {} đã phát – chuẩn bị nguyên vật liệu",
                o.order_number
            ),
            format!("{}\nSố dòng định mức: {}", order_lines(o), o.material_count),
            json!({ "order_number": o.order_number, "batch_no": o.batch_no }),
        ),
        NotificationFacts::ProductionShortage { order, shortages } => {
            const RESERVE: usize = 40;
            let mut body = format!("{}\nCòn thiếu:", order_lines(order));
            let mut listed = 0;
            for s in shortages.iter().take(MAX_LISTED_SHORTAGES) {
                let line = format!(
                    "\n- {} – {}: thiếu {} {}",
                    s.item.code, s.item.name, s.short_qty_base, s.item.base_uom_code
                );
                if body.chars().count() + line.chars().count() > BODY_MAX_CHARS - RESERVE {
                    break;
                }
                body.push_str(&line);
                listed += 1;
            }
            if listed < shortages.len() {
                body.push_str(&format!("\n… và {} hàng khác.", shortages.len() - listed));
            }
            (
                format!(
                    "Lệnh sản xuất {} thiếu {} nguyên vật liệu",
                    order.order_number,
                    shortages.len()
                ),
                body,
                json!({
                    "order_number": order.order_number,
                    "item_codes": shortages
                        .iter()
                        .take(listed)
                        .map(|s| s.item.code.as_str())
                        .collect::<Vec<_>>(),
                    "shortage_count": shortages.len(),
                }),
            )
        }
        NotificationFacts::VendorInvoiceVariance(f) => {
            let mut body = format!(
                "NCC: {} – {}\nSố hoá đơn: {}\nTổng tiền: {} {}",
                f.vendor_code,
                f.vendor_name,
                f.supplier_number,
                f.total_amount.normalize(),
                f.currency.as_str(),
            );
            if !f.lines.is_empty() {
                body.push_str("\nDòng lệch:");
            }
            const RESERVE: usize = 40;
            let mut listed = 0;
            for l in f.lines.iter().take(MAX_LISTED_SHORTAGES) {
                let mut line = format!(
                    "\n- Dòng {}: {} – {} ({})",
                    l.line_no, l.item_code, l.item_name, l.gr_number
                );
                if let Some(po_price) = l.po_price.filter(|p| *p != l.invoice_price) {
                    line.push_str(&format!(
                        "; giá đơn mua {} → hoá đơn {} /{}",
                        po_price.normalize(),
                        l.invoice_price.normalize(),
                        l.uom_code
                    ));
                }
                if l.gr_price != l.invoice_price {
                    line.push_str(&format!(
                        "; giá phiếu nhập {} → hoá đơn {} /{}",
                        l.gr_price.normalize(),
                        l.invoice_price.normalize(),
                        l.uom_code
                    ));
                }
                if let Some((ordered, invoiced)) = l.over_ordered {
                    line.push_str(&format!(
                        "; đã lập hoá đơn {} / đặt {} (đơn vị chính)",
                        invoiced.normalize(),
                        ordered.normalize()
                    ));
                }
                if body.chars().count() + line.chars().count() > BODY_MAX_CHARS - RESERVE {
                    break;
                }
                body.push_str(&line);
                listed += 1;
            }
            if listed < f.lines.len() {
                body.push_str(&format!("\n… và {} dòng khác.", f.lines.len() - listed));
            }
            (
                format!(
                    "Hoá đơn NCC {} lệch so với đơn mua / phiếu nhập – chờ duyệt",
                    f.invoice_number
                ),
                body,
                json!({
                    "invoice_number": f.invoice_number,
                    "supplier_number": f.supplier_number,
                    "vendor_code": f.vendor_code,
                    "line_count": f.lines.len(),
                }),
            )
        }
        NotificationFacts::LotRetestDue { lots } => {
            let (body, listed) = retest_lot_lines(lots);
            let lot_codes: Vec<&str> = lots[..listed].iter().map(|l| l.lot_code.as_str()).collect();
            let expired = lots.iter().filter(|l| l.expired).count();
            let title = if expired == 0 {
                format!("{} lô tới ngày kiểm lại – chờ kiểm nghiệm lại", lots.len())
            } else if expired == lots.len() {
                format!("{expired} lô hết hạn dùng – chờ đánh giá lại")
            } else {
                format!(
                    "{} lô tới ngày kiểm lại / hết hạn dùng – chờ kiểm nghiệm lại",
                    lots.len()
                )
            };
            (
                title,
                body,
                json!({ "lot_count": lots.len(), "lot_codes": lot_codes }),
            )
        }
        NotificationFacts::VendorPaymentPendingApproval(f) => {
            let (title, body) = payment_pending(f);
            (
                title,
                body,
                json!({ "payment_number": f.payment_number, "vendor_code": f.vendor_code }),
            )
        }
        NotificationFacts::CustomerReceiptPendingApproval(f) => {
            let (title, body) = receipt_pending(f);
            (
                title,
                body,
                json!({ "receipt_number": f.receipt_number, "customer_code": f.customer_code }),
            )
        }
        NotificationFacts::DeliveryProblem(f) => {
            let (title, body) = delivery_problem(f);
            (
                title,
                body,
                json!({ "issue_number": f.issue_number, "so_number": f.so_number }),
            )
        }
        NotificationFacts::VendorInvoiceDueDigest(digest) => {
            let (title, body) = due_digest(digest);
            (
                title,
                body,
                json!({
                    "date": digest.date,
                    "overdue": digest.overdue.count,
                    "due_soon": digest.due_soon.count,
                }),
            )
        }
        NotificationFacts::StockAlertDigest(digest) => {
            let (title, body) = alert_digest(digest);
            let c = digest.counts;
            (
                title,
                body,
                json!({
                    "date": digest.date,
                    "expired": c.expired,
                    "expiring": c.expiring,
                    "retest_due": c.retest_due,
                    "low_stock": c.low_stock,
                }),
            )
        }
    };
    let severity = match facts {
        NotificationFacts::StockAlertDigest(d) if d.counts.expired > 0 => Severity::Critical,
        _ => job.kind.severity(),
    };
    NewNotification {
        id: job.id,
        kind: job.kind,
        severity,
        title: truncate(title, TITLE_MAX_CHARS),
        body: truncate(body, BODY_MAX_CHARS),
        entity: Some((job.entity_type, job.entity_id)),
        data,
        actor_id: job.actor_id,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatched {
    Created { recipients: u64, email_queued: bool },
    AlreadyExists,
    NoRecipients,
    Skipped,
}

pub struct NotificationDispatcher<R, P> {
    repo: R,
    publisher: P,
}

impl<R: NotificationDispatchRepo, P: NotificationPublisher> NotificationDispatcher<R, P> {
    pub fn new(repo: R, publisher: P) -> Self {
        Self { repo, publisher }
    }

    pub async fn create(&self, job: &CreateNotificationJob) -> Result<Dispatched, AppError> {
        let Some(facts) = self
            .repo
            .facts(job.kind, job.entity_type, job.entity_id)
            .await?
        else {
            return Ok(Dispatched::Skipped);
        };
        let outcome = match self.repo.create(&render(job, &facts)).await? {
            NotificationCreated::NoRecipients => return Ok(Dispatched::NoRecipients),
            NotificationCreated::AlreadyExists => Dispatched::AlreadyExists,
            NotificationCreated::Created {
                recipients,
                email_queued,
            } => Dispatched::Created {
                recipients,
                email_queued,
            },
        };
        self.publisher
            .publish(NotificationEvent::Created { id: job.id })
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?;
        Ok(outcome)
    }

    pub async fn recall(&self, job: &RecallNotificationsJob) -> Result<usize, AppError> {
        let users = self.repo.recall(job.entity_type, job.entity_id).await?;
        for &user_id in &users {
            if let Err(e) = self
                .publisher
                .publish(NotificationEvent::Read { user_id })
                .await
            {
                tracing::warn!(%user_id, "không publish được sự kiện thu hồi thông báo: {e}");
            }
        }
        Ok(users.len())
    }

    pub async fn pending_emails(&self, id: Uuid) -> Result<Option<PendingEmails>, AppError> {
        Ok(self.repo.pending_emails(id).await?)
    }

    pub async fn mark_emailed(&self, id: Uuid, user_id: Uuid) -> Result<(), AppError> {
        Ok(self.repo.mark_emailed(id, user_id).await?)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Backlog {
    Items(Vec<NotificationResponse>),
    TooMany,
}

pub struct NotificationService<R, P> {
    repo: R,
    publisher: P,
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Unauthorized(NOT_A_USER.into()))
}

impl<R: NotificationRepo, P: NotificationPublisher> NotificationService<R, P> {
    pub fn new(repo: R, publisher: P) -> Self {
        Self { repo, publisher }
    }

    async fn publish_read(&self, user_id: Uuid) {
        if let Err(e) = self
            .publisher
            .publish(NotificationEvent::Read { user_id })
            .await
        {
            tracing::warn!(%user_id, "không publish được sự kiện đã đọc: {e}");
        }
    }

    pub async fn list(
        &self,
        actor: &Actor,
        query: NotificationListQuery,
    ) -> Result<Page<NotificationResponse>, AppError> {
        let user_id = user_id(actor)?;
        let (filter, page) = query.into_filter();
        let result = self.repo.list(user_id, &filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    pub async fn unread_count(&self, actor: &Actor) -> Result<UnreadCountResponse, AppError> {
        let count = self.repo.unread_count(user_id(actor)?).await?;
        Ok(UnreadCountResponse { count })
    }

    pub async fn mark_read(&self, actor: &Actor, id: Uuid) -> Result<(), AppError> {
        let user_id = user_id(actor)?;
        match self.repo.mark_read(user_id, id).await? {
            None => Err(AppError::NotFound(NOTIFICATION_NOT_FOUND.into())),
            Some(changed) => {
                if changed {
                    self.publish_read(user_id).await;
                }
                Ok(())
            }
        }
    }

    pub async fn mark_all_read(&self, actor: &Actor) -> Result<MarkAllReadResponse, AppError> {
        let user_id = user_id(actor)?;
        let updated = self.repo.mark_all_read(user_id).await?;
        if updated > 0 {
            self.publish_read(user_id).await;
        }
        Ok(MarkAllReadResponse { updated })
    }

    pub async fn backlog(&self, user_id: Uuid, after: Uuid) -> Result<Backlog, AppError> {
        let limit = i64::try_from(BACKLOG_LIMIT + 1).unwrap_or(i64::MAX);
        let items = self.repo.since(user_id, after, limit).await?;
        if items.len() > BACKLOG_LIMIT {
            return Ok(Backlog::TooMany);
        }
        Ok(Backlog::Items(items.into_iter().map(Into::into).collect()))
    }

    pub async fn unread_count_of(&self, user_id: Uuid) -> Result<u64, AppError> {
        Ok(self.repo.unread_count(user_id).await?)
    }

    pub async fn unread_counts(&self, user_ids: &[Uuid]) -> Result<Vec<(Uuid, u64)>, AppError> {
        Ok(self.repo.unread_counts(user_ids).await?)
    }

    pub async fn for_push(
        &self,
        id: Uuid,
        among: &[Uuid],
    ) -> Result<Option<(NotificationResponse, Vec<Uuid>)>, AppError> {
        if among.is_empty() {
            return Ok(None);
        }
        Ok(self
            .repo
            .for_push(id, among)
            .await?
            .map(|(record, users)| (record.into(), users)))
    }

    async fn preference_list(
        &self,
        actor: &Actor,
        user_id: Uuid,
    ) -> Result<Vec<NotificationPreferenceResponse>, AppError> {
        let chosen = self.repo.preferences(user_id).await?;
        Ok(NotificationType::ALL
            .iter()
            .copied()
            .filter(|t| t.received_by(|code| actor.has(code)))
            .map(|kind| NotificationPreferenceResponse {
                kind,
                label: kind.label(),
                email_enabled: chosen
                    .iter()
                    .find(|(t, _)| *t == kind)
                    .map_or(kind.email_by_default(), |(_, on)| *on),
                email_default: kind.email_by_default(),
            })
            .collect())
    }

    pub async fn preferences(
        &self,
        actor: &Actor,
    ) -> Result<Vec<NotificationPreferenceResponse>, AppError> {
        let user_id = user_id(actor)?;
        self.preference_list(actor, user_id).await
    }

    pub async fn set_preferences(
        &self,
        actor: &Actor,
        req: UpdateNotificationPreferencesRequest,
    ) -> Result<Vec<NotificationPreferenceResponse>, AppError> {
        let user_id = user_id(actor)?;
        let mut seen = HashSet::new();
        let mut prefs = Vec::with_capacity(req.items.len());
        for item in req.items {
            if !seen.insert(item.kind) {
                return Err(AppError::Validation(DUPLICATE_PREFERENCE.into()));
            }
            if !item.kind.received_by(|code| actor.has(code)) {
                return Err(AppError::Validation(format!(
                    "Bạn không nhận loại thông báo này: {}",
                    item.kind.label()
                )));
            }
            prefs.push((item.kind, item.email_enabled));
        }
        self.repo
            .set_preferences(user_id, &prefs, &actor.audit_id())
            .await?;
        self.preference_list(actor, user_id).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::{NaiveDate, Utc};
    use domain::{
        entities::{
            currency::Currency,
            notification::{NotificationRecord, Severity},
            vendor::VendorRef,
        },
        pagination::{PageRequest, Paged},
        permissions::codes,
        repositories::{
            RepoError,
            notification::{NotificationFilter, PublishError},
        },
    };
    use rust_decimal::Decimal;

    use super::*;
    use crate::dto::notification::NotificationPreferenceItem;

    fn lot(i: usize) -> PendingLot {
        PendingLot {
            lot_code: format!("LOT2611-{i:04}"),
            item_code: "GLY".into(),
            item_name: "Glycerin".into(),
        }
    }

    fn qc_job() -> CreateNotificationJob {
        CreateNotificationJob::new(
            NotificationType::LotQcPending,
            NotificationEntity::GoodsReceipt,
            Uuid::now_v7(),
            Some(Uuid::now_v7()),
        )
    }

    fn job(kind: NotificationType, entity: NotificationEntity) -> CreateNotificationJob {
        CreateNotificationJob::new(kind, entity, Uuid::now_v7(), None)
    }

    #[test]
    fn delivery_problem_tells_who_and_what() {
        let facts = NotificationFacts::DeliveryProblem(Box::new(DeliveryProblemFacts {
            issue_number: "GI2612-0007".into(),
            customer: Some("K1 – Khách 1".into()),
            so_number: Some("SO2612-0002".into()),
            receiver_name: "Chị Lan".into(),
            receiver_phone: Some("0909".into()),
            note: "Thiếu 2 thùng".into(),
            confirmed_at: chrono::DateTime::parse_from_rfc3339("2026-12-21T03:05:00Z")
                .unwrap()
                .to_utc(),
        }));
        let n = render(
            &job(
                NotificationType::DeliveryProblem,
                NotificationEntity::StockIssue,
            ),
            &facts,
        );
        assert_eq!(
            n.title,
            "Khách báo có vấn đề khi nhận hàng – phiếu xuất GI2612-0007"
        );
        assert!(n.body.contains("Khách hàng: K1 – Khách 1"));
        assert!(n.body.contains("Đơn bán: SO2612-0002"));
        assert!(n.body.contains("Người nhận: Chị Lan – 0909"));
        assert!(n.body.contains("Lúc: 10:05 21/12/2026"));
        assert!(n.body.contains("Vấn đề: Thiếu 2 thùng"));
        assert_eq!(n.data["issue_number"], "GI2612-0007");
    }

    #[test]
    fn payment_pending_tells_amount_and_advance() {
        let facts = |allocated: i64, invoices: i64| {
            NotificationFacts::VendorPaymentPendingApproval(Box::new(PaymentPendingFacts {
                payment_number: "VP2612-0001".into(),
                vendor_code: "V1".into(),
                vendor_name: "NCC 1".into(),
                payment_date: NaiveDate::from_ymd_opt(2026, 12, 5).unwrap(),
                method: PaymentMethod::BankTransfer,
                currency: Currency::Vnd,
                amount: Decimal::new(100_000_000, 2),
                allocated_amount: Decimal::from(allocated),
                invoice_count: invoices,
                submitted_by: Some("ketoan".into()),
            }))
        };
        let job = job(
            NotificationType::VendorPaymentPendingApproval,
            NotificationEntity::VendorPayment,
        );
        let n = render(&job, &facts(400_000, 2));
        assert_eq!(n.title, "Phiếu chi VP2612-0001 chờ duyệt");
        assert!(
            n.body
                .contains("1000000 VND (chuyển khoản), ngày chi 05/12/2026")
        );
        assert!(
            n.body
                .contains("400000 VND vào 2 hoá đơn, trả trước 600000 VND")
        );
        assert!(n.body.contains("Người gửi duyệt: ketoan"));
        assert_eq!(n.data["payment_number"], "VP2612-0001");
        assert!(
            render(&job, &facts(1_000_000, 1))
                .body
                .contains("đủ vào 1 hoá đơn")
        );
        assert!(render(&job, &facts(0, 0)).body.contains("trả trước"));
    }

    #[test]
    fn receipt_pending_tells_amount_and_advance() {
        let facts = |allocated: i64, invoices: i64| {
            NotificationFacts::CustomerReceiptPendingApproval(Box::new(ReceiptPendingFacts {
                receipt_number: "RC2612-0001".into(),
                customer_code: "K1".into(),
                customer_name: "Khách 1".into(),
                receipt_date: NaiveDate::from_ymd_opt(2026, 12, 5).unwrap(),
                method: PaymentMethod::Cash,
                currency: Currency::Vnd,
                amount: Decimal::from(1_000_000),
                allocated_amount: Decimal::from(allocated),
                invoice_count: invoices,
                submitted_by: Some("thungan".into()),
            }))
        };
        let job = job(
            NotificationType::CustomerReceiptPendingApproval,
            NotificationEntity::CustomerReceipt,
        );
        let n = render(&job, &facts(400_000, 2));
        assert_eq!(n.title, "Phiếu thu RC2612-0001 chờ duyệt");
        assert!(n.body.contains("Khách hàng: K1 – Khách 1"));
        assert!(
            n.body
                .contains("1000000 VND (tiền mặt), ngày thu 05/12/2026")
        );
        assert!(
            n.body
                .contains("400000 VND vào 2 hoá đơn, khách trả trước 600000 VND")
        );
        assert!(n.body.contains("Người gửi duyệt: thungan"));
        assert_eq!(n.data["receipt_number"], "RC2612-0001");
        assert!(
            render(&job, &facts(1_000_000, 1))
                .body
                .contains("đủ vào 1 hoá đơn")
        );
        assert!(render(&job, &facts(0, 0)).body.contains("khách trả trước"));
    }

    #[test]
    fn due_digest_lists_groups_per_currency_and_stays_short() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let invoice = |i: i64, days: i64| PayableInvoice {
            id: Uuid::nil(),
            invoice_number: format!("VI2612-{i:04}"),
            series: None,
            number: i.to_string(),
            vendor: VendorRef {
                id: Uuid::nil(),
                code: "V1".into(),
                name: "Nhà cung cấp ".repeat(6),
                is_active: true,
            },
            invoice_date: today,
            due_date: Some(today + chrono::Duration::days(days)),
            currency: Currency::Vnd,
            exchange_rate: Decimal::ONE,
            total_amount: Decimal::from(500),
            paid_amount: Decimal::ZERO,
            outstanding_amount: Decimal::from(500),
            days_overdue: Some((-days).max(0)),
        };
        let digest = DueDigest {
            date: today,
            overdue: DueGroup {
                count: 12,
                totals: vec![
                    (Currency::Vnd, Decimal::from(6000)),
                    (Currency::Usd, Decimal::from(20)),
                ],
                invoices: (1..=5).map(|i| invoice(i, -i)).collect(),
            },
            due_soon: DueGroup {
                count: 1,
                totals: vec![(Currency::Vnd, Decimal::from(500))],
                invoices: vec![invoice(9, 0)],
            },
        };
        let n = render(
            &job(
                NotificationType::VendorInvoiceDueDigest,
                NotificationEntity::Payable,
            ),
            &NotificationFacts::VendorInvoiceDueDigest(Box::new(digest)),
        );
        assert_eq!(
            n.title,
            "Công nợ NCC 16/12/2026: 12 hoá đơn quá hạn, 1 hoá đơn sắp đến hạn"
        );
        assert!(
            n.body
                .contains("Quá hạn (12 hoá đơn, còn nợ 6000 VND và 20 USD):"),
            "{}",
            n.body
        );
        assert!(n.body.contains("(quá 1 ngày), còn nợ 500 VND"));
        assert!(n.body.contains("(hôm nay), còn nợ 500 VND"));
        assert!(n.body.contains("hoá đơn khác."));
        assert!(n.body.chars().count() < BODY_MAX_CHARS);
        assert_eq!(n.severity, Severity::Warning);
        assert_eq!(n.data["overdue"], 12);
        assert_eq!(n.data["due_soon"], 1);
    }

    #[test]
    fn qc_pending_lists_lots_and_caps_length() {
        let job = qc_job();
        let facts = NotificationFacts::LotQcPending {
            doc_number: "GR2611-0001".into(),
            lots: vec![lot(1), lot(2)],
        };
        let n = render(&job, &facts);
        assert_eq!(n.id, job.id);
        assert_eq!(n.title, "2 lô chờ kiểm nghiệm – phiếu nhập GR2611-0001");
        assert!(n.body.contains("- LOT2611-0001 · GLY – Glycerin"));
        assert_eq!(
            n.entity,
            Some((NotificationEntity::GoodsReceipt, job.entity_id))
        );
        assert_eq!(n.data["lot_count"], 2);
        assert_eq!(n.actor_id, job.actor_id);

        let many: Vec<PendingLot> = (1..=30)
            .map(|i| PendingLot {
                item_name: "X".repeat(255),
                ..lot(i)
            })
            .collect();
        let n = render(
            &job,
            &NotificationFacts::LotQcPending {
                doc_number: "GR2611-0002".into(),
                lots: many,
            },
        );
        assert!(n.body.chars().count() <= 1000, "{}", n.body.len());
        assert!(n.body.contains("lô khác."));
        assert_eq!(n.data["lot_codes"].as_array().unwrap().len(), 20);
        assert_eq!(n.data["lot_count"], 30);
    }

    #[test]
    fn period_reopened_shows_reason_and_whether_still_open() {
        let job = CreateNotificationJob::new(
            NotificationType::InventoryPeriodReopened,
            NotificationEntity::InventoryPeriod,
            Uuid::now_v7(),
            Some(Uuid::now_v7()),
        );
        let facts = |still_open| NotificationFacts::InventoryPeriodReopened {
            period: "2026-11".parse().unwrap(),
            reason: "Bổ sung hoá đơn về muộn".into(),
            still_open,
        };
        let n = render(&job, &facts(true));
        assert_eq!(n.title, "Kỳ kho 11/2026 đã được mở lại");
        assert!(n.body.starts_with("Lý do: Bổ sung hoá đơn về muộn\n"));
        assert!(n.body.contains("Khoá lại kỳ"));
        assert_eq!(n.data, json!({ "period": "2026-11" }));
        assert_eq!(
            n.entity,
            Some((NotificationEntity::InventoryPeriod, job.entity_id))
        );
        assert!(
            render(&job, &facts(false))
                .body
                .ends_with("Kỳ đã được khoá lại.")
        );
    }

    fn alert_digest_facts(expired: u64, expiring: u64, low: u64) -> NotificationFacts {
        use domain::entities::{
            item::{ItemRef, ItemType},
            stock::{LotStatus, LotSummary},
            stock_alert::{AlertCounts, AlertDigest, ExpiringLot, LowStockItem},
        };
        use rust_decimal::Decimal;
        let item = ItemRef {
            id: Uuid::nil(),
            code: "GLY".into(),
            name: "Glycerin 99,5%".into(),
            item_type: ItemType::RawMaterial,
            base_uom_code: "KG".into(),
            is_active: true,
        };
        let lot = |i: u64, days_left: i32| ExpiringLot {
            item: item.clone(),
            lot: LotSummary {
                id: Uuid::now_v7(),
                lot_code: format!("LOT2612-{i:04}"),
                status: LotStatus::Released,
                vendor_lot_code: None,
                expiry: Some(PartialDate::parse("2027-01").unwrap()),
                is_expired: days_left <= 0,
                received_at: Utc::now(),
            },
            days_left,
            warning_days: 90,
            qty_base: Decimal::new(12_500, 3),
            value_vnd: Decimal::ZERO,
            balances: Vec::new(),
        };
        NotificationFacts::StockAlertDigest(Box::new(AlertDigest {
            date: NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(),
            counts: AlertCounts {
                expired,
                expiring,
                retest_due: 0,
                low_stock: low,
            },
            expired: (0..expired.min(5)).map(|i| lot(i, -3)).collect(),
            expiring: (0..expiring.min(5)).map(|i| lot(100 + i, 30)).collect(),
            retest_due: Vec::new(),
            low_stock: (0..low.min(5))
                .map(|_| LowStockItem {
                    item: item.clone(),
                    min_stock_qty_base: Decimal::from(100),
                    reorder_qty_base: Some(Decimal::from(250)),
                    released_qty_base: Decimal::from(30),
                    quarantine_qty_base: Decimal::from(20),
                    on_order_qty_base: Decimal::ZERO,
                })
                .collect(),
        }))
    }

    #[test]
    fn production_notifications_describe_order_and_shortages() {
        use chrono::NaiveDate;
        use domain::{
            entities::{
                item::{ItemRef, ItemType},
                production::{MaterialShortage, ProductionType},
            },
            repositories::notification::OrderSummary,
        };
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let order = OrderSummary {
            order_number: "MO2612-0001".into(),
            batch_no: "KX2612-01".into(),
            production_type: ProductionType::Packaging,
            item_code: "TP-SERUM30".into(),
            item_name: "Serum 30 ml".into(),
            planned_qty: "5000".parse().unwrap(),
            uom_code: "CHAI".into(),
            planned_start: day(2),
            planned_end: day(3),
            material_count: 3,
        };
        let job = |kind| {
            CreateNotificationJob::new(
                kind,
                NotificationEntity::ProductionOrder,
                Uuid::now_v7(),
                Some(Uuid::now_v7()),
            )
        };
        let n = render(
            &job(NotificationType::ProductionOrderReleased),
            &NotificationFacts::ProductionOrderReleased(Box::new(order.clone())),
        );
        assert_eq!(
            n.title,
            "Lệnh sản xuất MO2612-0001 đã phát – chuẩn bị nguyên vật liệu"
        );
        assert!(
            n.body.starts_with(
                "Lệnh MO2612-0001 (chiết rót – đóng gói): TP-SERUM30 – Serum 30 ml\n\
                 Lượng: 5000 CHAI, số lô ra KX2612-01\nKế hoạch: 02/12/2026 – 03/12/2026"
            ),
            "{}",
            n.body
        );
        assert_eq!(n.severity, Severity::Info);

        let short = |code: &str, qty: &str| MaterialShortage {
            item: ItemRef {
                id: Uuid::now_v7(),
                code: code.into(),
                name: "Chai 30 ml".into(),
                item_type: ItemType::Packaging,
                base_uom_code: "PCS".into(),
                is_active: true,
            },
            is_lot_managed: false,
            required_qty_base: "5026".parse().unwrap(),
            issued_qty_base: "0".parse().unwrap(),
            reserved_qty_base: "4000".parse().unwrap(),
            available_qty_base: "0".parse().unwrap(),
            short_qty_base: qty.parse().unwrap(),
        };
        let n = render(
            &job(NotificationType::ProductionShortage),
            &NotificationFacts::ProductionShortage {
                order: Box::new(order.clone()),
                shortages: vec![short("BB-CHAI30", "1026")],
            },
        );
        assert_eq!(n.title, "Lệnh sản xuất MO2612-0001 thiếu 1 nguyên vật liệu");
        assert!(
            n.body
                .ends_with("Còn thiếu:\n- BB-CHAI30 – Chai 30 ml: thiếu 1026 PCS"),
            "{}",
            n.body
        );
        assert_eq!(n.severity, Severity::Warning);
        assert_eq!(
            n.data,
            json!({"order_number": "MO2612-0001", "item_codes": ["BB-CHAI30"], "shortage_count": 1})
        );

        let long = |i: usize| MaterialShortage {
            item: ItemRef {
                code: format!("NL-{i:02}"),
                name: "Chiết xuất thảo mộc ".repeat(6),
                ..short("x", "1").item
            },
            ..short("x", "12.5")
        };
        let n = render(
            &job(NotificationType::ProductionShortage),
            &NotificationFacts::ProductionShortage {
                order: Box::new(order.clone()),
                shortages: (1..=20).map(long).collect(),
            },
        );
        let listed = n.body.matches("\n- NL-").count();
        assert!(listed > 0 && listed < MAX_LISTED_SHORTAGES, "{listed}");
        assert!(n.body.chars().count() <= BODY_MAX_CHARS);
        assert!(
            n.body
                .ends_with(&format!("… và {} hàng khác.", 20 - listed)),
            "{}",
            n.body
        );
        assert_eq!(n.data["item_codes"].as_array().unwrap().len(), listed);
        assert_eq!(n.data["shortage_count"], 20);

        let n = render(
            &CreateNotificationJob::new(
                NotificationType::BomPendingApproval,
                NotificationEntity::Bom,
                Uuid::now_v7(),
                None,
            ),
            &NotificationFacts::BomPendingApproval {
                item_code: "BTP-SERUM".into(),
                item_name: "Bán thành phẩm serum".into(),
                version: 2,
                production_type: ProductionType::Compounding,
                effective_from: day(5),
                line_count: 6,
            },
        );
        assert_eq!(n.title, "Công thức BTP-SERUM v2 chờ duyệt");
        assert!(
            n.body.contains("Loại: pha chế\nHiệu lực từ: 05/12/2026"),
            "{}",
            n.body
        );
    }

    #[test]
    fn stock_alert_digest_summarizes_groups_and_escalates_expired_lots() {
        let job = CreateNotificationJob::new(
            NotificationType::StockAlertDigest,
            NotificationEntity::StockAlert,
            Uuid::now_v7(),
            None,
        );
        let n = render(&job, &alert_digest_facts(2, 40, 1));
        assert_eq!(
            n.title,
            "Cảnh báo kho 02/12/2026: 2 lô hết hạn, 40 lô sắp hết hạn, 1 hàng dưới tồn tối thiểu"
        );
        assert_eq!(n.severity, Severity::Critical);
        assert!(n.body.starts_with("Đã hết hạn (2 lô)"), "{}", n.body);
        assert!(
            n.body
                .contains("- LOT2612-0000 · GLY – Glycerin 99,5%: hạn 01/2027, tồn 12.5 KG")
        );
        assert!(n.body.contains("(còn 30 ngày)"));
        assert!(n.body.contains("lô khác."), "{}", n.body);
        assert!(
            n.body
                .contains("- GLY – Glycerin 99,5%: có 50 / tối thiểu 100 KG, gợi ý đặt 250")
        );
        assert!(!n.body.contains("kiểm lại ("));
        assert!(n.body.chars().count() <= BODY_MAX_CHARS);
        assert_eq!(
            n.data,
            json!({"date": "2026-12-02", "expired": 2, "expiring": 40, "retest_due": 0, "low_stock": 1})
        );
        assert_eq!(n.actor_id, None);

        let n = render(&job, &alert_digest_facts(0, 1, 0));
        assert_eq!(n.severity, Severity::Warning);
        assert_eq!(n.title, "Cảnh báo kho 02/12/2026: 1 lô sắp hết hạn");
    }

    #[test]
    fn invoice_variance_lists_price_and_quantity_differences() {
        use domain::{
            entities::currency::Currency,
            repositories::notification::{InvoiceVarianceFacts, InvoiceVarianceLine},
        };
        use rust_decimal::Decimal;
        let job = CreateNotificationJob::new(
            NotificationType::VendorInvoiceVariance,
            NotificationEntity::VendorInvoice,
            Uuid::now_v7(),
            None,
        );
        let line = |no: i32, invoice_price: i64, over: Option<(i64, i64)>| InvoiceVarianceLine {
            line_no: no,
            item_code: "GLY".into(),
            item_name: "Glycerin".into(),
            gr_number: "GR2612-0001".into(),
            uom_code: "kg".into(),
            po_price: Some(Decimal::from(24_000)).filter(|_| no == 1),
            gr_price: Decimal::from(25_000),
            invoice_price: Decimal::from(invoice_price),
            over_ordered: over.map(|(o, i)| (Decimal::from(o), Decimal::from(i))),
        };
        let mut lines = vec![line(1, 26_000, None), line(2, 25_000, Some((100, 140)))];
        lines.extend((3..=20).map(|no| line(no, 25_500, None)));
        let n = render(
            &job,
            &NotificationFacts::VendorInvoiceVariance(Box::new(InvoiceVarianceFacts {
                invoice_number: "VI2612-0001".into(),
                supplier_number: "1C26TAA-0000123".into(),
                vendor_code: "V1".into(),
                vendor_name: "Hoá chất A".into(),
                total_amount: Decimal::from(28_080_000),
                currency: Currency::Vnd,
                lines,
            })),
        );
        assert_eq!(
            n.title,
            "Hoá đơn NCC VI2612-0001 lệch so với đơn mua / phiếu nhập – chờ duyệt"
        );
        assert_eq!(n.severity, Severity::Warning);
        assert!(n.body.contains("NCC: V1 – Hoá chất A"));
        assert!(n.body.contains("Số hoá đơn: 1C26TAA-0000123"));
        assert!(n.body.contains("Tổng tiền: 28080000 VND"));
        assert!(n.body.contains(
            "- Dòng 1: GLY – Glycerin (GR2612-0001); giá đơn mua 24000 → hoá đơn 26000 /kg; \
             giá phiếu nhập 25000 → hoá đơn 26000 /kg"
        ));
        assert!(n.body.contains(
            "- Dòng 2: GLY – Glycerin (GR2612-0001); đã lập hoá đơn 140 / đặt 100 (đơn vị chính)"
        ));
        assert!(n.body.chars().count() <= BODY_MAX_CHARS);
        assert!(!n.body.contains("- Dòng 16:"));
        let listed = n.body.matches("\n- Dòng ").count();
        assert!(
            n.body
                .ends_with(&format!("… và {} dòng khác.", 20 - listed))
        );
        assert_eq!(n.data["supplier_number"], "1C26TAA-0000123");
        assert_eq!(n.data["line_count"], 20);
    }

    #[test]
    fn po_confirmed_shows_vendor_and_expected_date() {
        let job = CreateNotificationJob::new(
            NotificationType::PoConfirmed,
            NotificationEntity::PurchaseOrder,
            Uuid::now_v7(),
            None,
        );
        let n = render(
            &job,
            &NotificationFacts::PoConfirmed {
                po_number: "PO2611-0001".into(),
                vendor_code: "V1".into(),
                vendor_name: "Hoá chất A".into(),
                expected_delivery_date: NaiveDate::from_ymd_opt(2026, 12, 5),
                line_count: 3,
            },
        );
        assert_eq!(n.title, "Phiếu mua hàng PO2611-0001 đã được xác nhận");
        assert!(n.body.contains("V1 – Hoá chất A"));
        assert!(n.body.contains("05/12/2026"));
        assert!(n.body.contains("Số dòng hàng: 3"));
        assert_eq!(n.data["po_number"], "PO2611-0001");
    }

    #[test]
    fn lot_qc_tells_what_to_do_next_from_the_bins() {
        let facts = |bins: &[(&str, BinType)], notes: Option<&str>| NotificationFacts::LotQc {
            lot_code: "LOT2611-0007".into(),
            item_code: "GLY".into(),
            item_name: "Glycerin".into(),
            qty_base: "125.5".parse().unwrap(),
            base_uom_code: "KG".into(),
            bins: bins.iter().map(|(p, t)| ((*p).to_owned(), *t)).collect(),
            vendor: Some("V1 – Hoá chất A".into()),
            source_number: Some("GR2611-0003".into()),
            notes: notes.map(str::to_owned),
        };
        let job =
            |kind| CreateNotificationJob::new(kind, NotificationEntity::Lot, Uuid::now_v7(), None);
        let temp = [("K1/NL/TT", BinType::Temporary)];

        let n = render(
            &job(NotificationType::LotReleased),
            &facts(&temp, Some("Đạt")),
        );
        assert_eq!(n.title, "Lô LOT2611-0007 (GLY) đã được QC duyệt");
        assert_eq!(
            n.body,
            "Hàng: GLY – Glycerin\nTồn hiện có: 125.5 KG\nĐang ở: K1/NL/TT\n\
             Cần chuyển sang vị trí bảo quản.\nChứng từ nhập: GR2611-0003\n\
             Nhà cung cấp: V1 – Hoá chất A\nKết luận QC: Đạt"
        );
        assert_eq!(
            n.data,
            json!({"lot_code": "LOT2611-0007", "item_code": "GLY"})
        );
        assert_eq!(n.entity.unwrap().0, NotificationEntity::Lot);

        let kept = [("K1/NL/A01", BinType::Preservation)];
        let n = render(&job(NotificationType::LotReleased), &facts(&kept, None));
        assert!(!n.body.contains("Cần chuyển"), "{}", n.body);

        let n = render(
            &job(NotificationType::LotRejected),
            &facts(&temp, Some("Sai màu")),
        );
        assert_eq!(n.title, "Lô LOT2611-0007 (GLY) không đạt QC");
        assert!(n.body.contains("khu hàng trả về / loại bỏ"), "{}", n.body);
        assert!(n.body.ends_with("Lý do: Sai màu"), "{}", n.body);

        let n = render(
            &job(NotificationType::LotQcPending),
            &facts(&kept, Some("Khiếu nại")),
        );
        assert_eq!(n.title, "Lô LOT2611-0007 (GLY) được đưa về chờ kiểm nghiệm");
        assert!(n.body.contains("Cần chuyển về khu tạm trữ"), "{}", n.body);

        let many: Vec<(String, BinType)> = (1..=12)
            .map(|i| (format!("K1/NL/A{i:02}"), BinType::Preservation))
            .collect();
        let refs: Vec<(&str, BinType)> = many.iter().map(|(p, t)| (p.as_str(), *t)).collect();
        let n = render(
            &job(NotificationType::LotRejected),
            &facts(&refs, Some("x")),
        );
        assert!(n.body.contains("K1/NL/A10, và 2 vị trí khác"), "{}", n.body);
        let n = render(&job(NotificationType::LotRejected), &facts(&[], Some("x")));
        assert!(!n.body.contains("Đang ở"), "{}", n.body);
        assert!(!n.body.contains("Cần chuyển"), "{}", n.body);

        let n = render(
            &job(NotificationType::LotRetestDue),
            &facts(&[("K1/NL/A01", BinType::Preservation)], None),
        );
        assert_eq!(n.title, "Lô LOT2611-0007 (GLY) chờ kiểm nghiệm lại");
        assert!(n.body.contains("giữ nguyên vị trí"), "{}", n.body);
        assert!(!n.body.contains("Cần chuyển"), "{}", n.body);
        assert_eq!(n.severity, Severity::Warning);
    }

    #[test]
    fn retest_digest_names_expired_lots() {
        let lot = |code: &str, expired: bool| RetestLot {
            lot_code: code.to_owned(),
            item_code: "NL-01".to_owned(),
            item_name: "Glycerin".to_owned(),
            due_date: NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(),
            expired,
        };
        let job = CreateNotificationJob::new(
            NotificationType::LotRetestDue,
            NotificationEntity::StockAlert,
            Uuid::now_v7(),
            None,
        );
        let n = render(
            &job,
            &NotificationFacts::LotRetestDue {
                lots: vec![lot("L1", true)],
            },
        );
        assert_eq!(n.title, "1 lô hết hạn dùng – chờ đánh giá lại");
        assert!(
            n.body
                .contains("- L1 · NL-01 – Glycerin (hết hạn 10/12/2026)"),
            "{}",
            n.body
        );

        let n = render(
            &job,
            &NotificationFacts::LotRetestDue {
                lots: vec![lot("L1", true), lot("L2", false)],
            },
        );
        assert_eq!(
            n.title,
            "2 lô tới ngày kiểm lại / hết hạn dùng – chờ kiểm nghiệm lại"
        );
        assert!(n.body.contains("(kiểm lại 10/12/2026)"), "{}", n.body);
    }

    #[test]
    fn retest_digest_lists_lots_within_the_body_limit() {
        let lot = |i: usize, name: &str| RetestLot {
            lot_code: format!("LOT2612-{i:04}"),
            item_code: format!("NL-{i:02}"),
            item_name: name.to_owned(),
            due_date: NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(),
            expired: false,
        };
        let job = CreateNotificationJob::new(
            NotificationType::LotRetestDue,
            NotificationEntity::StockAlert,
            Uuid::now_v7(),
            None,
        );
        let few = vec![lot(1, "Glycerin"), lot(2, "Propylene glycol")];
        let n = render(&job, &NotificationFacts::LotRetestDue { lots: few });
        assert_eq!(n.title, "2 lô tới ngày kiểm lại – chờ kiểm nghiệm lại");
        assert_eq!(
            n.body,
            "Đã tới ngày kiểm lại, chuyển sang chờ kiểm nghiệm lại:\n\
             - LOT2612-0001 · NL-01 – Glycerin (kiểm lại 04/12/2026)\n\
             - LOT2612-0002 · NL-02 – Propylene glycol (kiểm lại 04/12/2026)\n\
             Các lô bị khoá xuất sản xuất / bán cho tới khi QC kết luận; giữ nguyên vị trí, lấy \
             mẫu bằng phiếu xuất mẫu QC."
        );
        assert_eq!(n.data["lot_codes"], json!(["LOT2612-0001", "LOT2612-0002"]));
        assert_eq!(
            n.entity,
            Some((NotificationEntity::StockAlert, job.entity_id))
        );

        let long = "Chiết xuất rau má hữu cơ tiêu chuẩn mỹ phẩm ".repeat(3);
        let many: Vec<RetestLot> = (1..=40).map(|i| lot(i, &long)).collect();
        let n = render(&job, &NotificationFacts::LotRetestDue { lots: many });
        assert!(n.body.chars().count() <= BODY_MAX_CHARS, "{}", n.body);
        let listed = n.body.matches("\n- LOT").count();
        assert!(listed > 0 && listed < MAX_LISTED_LOTS, "{listed}");
        assert!(
            n.body
                .contains(&format!("\n… và {} lô khác.\nCác lô bị khoá", 40 - listed)),
            "{}",
            n.body
        );
        assert!(n.body.ends_with("phiếu xuất mẫu QC."), "{}", n.body);
        assert_eq!(n.data["lot_codes"].as_array().unwrap().len(), listed);
        assert_eq!(n.data["lot_count"], 40);
    }

    #[derive(Default)]
    struct FakeBus(Mutex<Vec<NotificationEvent>>, bool);

    impl NotificationPublisher for &FakeBus {
        async fn publish(&self, event: NotificationEvent) -> Result<(), PublishError> {
            if self.1 {
                return Err(PublishError("down".into()));
            }
            self.0.lock().unwrap().push(event);
            Ok(())
        }
    }

    struct FakeDispatch {
        facts: Option<NotificationFacts>,
        created: NotificationCreated,
    }

    impl NotificationDispatchRepo for FakeDispatch {
        async fn facts(
            &self,
            _: NotificationType,
            _: NotificationEntity,
            _: Uuid,
        ) -> Result<Option<NotificationFacts>, RepoError> {
            Ok(self.facts.clone())
        }
        async fn create(&self, _: &NewNotification) -> Result<NotificationCreated, RepoError> {
            Ok(self.created)
        }
        async fn recall(&self, _: NotificationEntity, _: Uuid) -> Result<Vec<Uuid>, RepoError> {
            Ok(vec![Uuid::from_u128(1), Uuid::from_u128(2)])
        }
        async fn pending_emails(&self, _: Uuid) -> Result<Option<PendingEmails>, RepoError> {
            Ok(None)
        }
        async fn mark_emailed(&self, _: Uuid, _: Uuid) -> Result<(), RepoError> {
            Ok(())
        }
    }

    fn qc_facts() -> Option<NotificationFacts> {
        Some(NotificationFacts::LotQcPending {
            doc_number: "GR2611-0001".into(),
            lots: vec![lot(1)],
        })
    }

    #[tokio::test]
    async fn dispatch_publishes_after_create_and_on_retry_only() {
        let job = qc_job();
        let bus = FakeBus::default();
        let created = NotificationCreated::Created {
            recipients: 2,
            email_queued: true,
        };
        let cases = [
            (
                qc_facts(),
                created,
                Dispatched::Created {
                    recipients: 2,
                    email_queued: true,
                },
                1,
            ),
            (
                qc_facts(),
                NotificationCreated::AlreadyExists,
                Dispatched::AlreadyExists,
                2,
            ),
            (
                qc_facts(),
                NotificationCreated::NoRecipients,
                Dispatched::NoRecipients,
                2,
            ),
            (None, created, Dispatched::Skipped, 2),
        ];
        for (facts, created, expected, published) in cases {
            let d = NotificationDispatcher::new(FakeDispatch { facts, created }, &bus);
            assert_eq!(d.create(&job).await.unwrap(), expected);
            assert_eq!(bus.0.lock().unwrap().len(), published);
        }
        assert_eq!(
            bus.0.lock().unwrap()[0],
            NotificationEvent::Created { id: job.id }
        );

        let down = FakeBus(Mutex::default(), true);
        let d = NotificationDispatcher::new(
            FakeDispatch {
                facts: qc_facts(),
                created,
            },
            &down,
        );
        assert!(matches!(d.create(&job).await, Err(AppError::Internal(_))));
    }

    #[tokio::test]
    async fn recall_tells_affected_users_and_survives_a_bus_outage() {
        let job = RecallNotificationsJob {
            entity_type: NotificationEntity::PurchaseOrder,
            entity_id: Uuid::now_v7(),
        };
        for down in [false, true] {
            let bus = FakeBus(Mutex::default(), down);
            let d = NotificationDispatcher::new(
                FakeDispatch {
                    facts: None,
                    created: NotificationCreated::NoRecipients,
                },
                &bus,
            );
            assert_eq!(d.recall(&job).await.unwrap(), 2);
            let sent = bus.0.lock().unwrap().clone();
            let expected = if down {
                vec![]
            } else {
                [1, 2]
                    .map(|n| NotificationEvent::Read {
                        user_id: Uuid::from_u128(n),
                    })
                    .to_vec()
            };
            assert_eq!(sent, expected);
        }
    }

    #[derive(Default)]
    struct FakeInbox {
        read: Mutex<Option<Option<bool>>>,
        prefs: Mutex<Vec<(NotificationType, bool)>>,
        since: usize,
    }

    fn record() -> NotificationRecord {
        NotificationRecord {
            id: Uuid::now_v7(),
            kind: NotificationType::LotQcPending,
            severity: Severity::Warning,
            title: "T".into(),
            body: "B".into(),
            entity: None,
            data: json!({}),
            created_by: None,
            created_at: Utc::now(),
            read_at: None,
        }
    }

    impl NotificationRepo for FakeInbox {
        async fn list(
            &self,
            _: Uuid,
            _: &NotificationFilter,
            _: PageRequest,
        ) -> Result<Paged<NotificationRecord>, RepoError> {
            Ok(Paged {
                items: vec![record()],
                total: 1,
            })
        }
        async fn unread_count(&self, _: Uuid) -> Result<u64, RepoError> {
            Ok(3)
        }
        async fn unread_counts(&self, ids: &[Uuid]) -> Result<Vec<(Uuid, u64)>, RepoError> {
            Ok(ids.iter().map(|id| (*id, 0)).collect())
        }
        async fn mark_read(&self, _: Uuid, _: Uuid) -> Result<Option<bool>, RepoError> {
            Ok(self.read.lock().unwrap().unwrap_or(None))
        }
        async fn mark_all_read(&self, _: Uuid) -> Result<u64, RepoError> {
            Ok(0)
        }
        async fn since(
            &self,
            _: Uuid,
            _: Uuid,
            limit: i64,
        ) -> Result<Vec<NotificationRecord>, RepoError> {
            let n = self.since.min(usize::try_from(limit).unwrap());
            Ok((0..n).map(|_| record()).collect())
        }
        async fn for_push(
            &self,
            _: Uuid,
            among: &[Uuid],
        ) -> Result<Option<(NotificationRecord, Vec<Uuid>)>, RepoError> {
            Ok(Some((record(), among.to_vec())))
        }
        async fn preferences(&self, _: Uuid) -> Result<Vec<(NotificationType, bool)>, RepoError> {
            Ok(self.prefs.lock().unwrap().clone())
        }
        async fn set_preferences(
            &self,
            _: Uuid,
            prefs: &[(NotificationType, bool)],
            _: &str,
        ) -> Result<(), RepoError> {
            let mut stored = self.prefs.lock().unwrap();
            for (t, on) in prefs {
                stored.retain(|(k, _)| k != t);
                stored.push((*t, *on));
            }
            Ok(())
        }
    }

    fn qc_user() -> Actor {
        Actor::user(Uuid::now_v7(), [codes::LOT_QC.to_owned()])
    }

    #[tokio::test]
    async fn mark_read_publishes_only_when_something_changed() {
        let bus = FakeBus::default();
        let svc = NotificationService::new(FakeInbox::default(), &bus);
        let actor = qc_user();

        *svc.repo.read.lock().unwrap() = Some(None);
        assert!(matches!(
            svc.mark_read(&actor, Uuid::now_v7()).await,
            Err(AppError::NotFound(_))
        ));
        *svc.repo.read.lock().unwrap() = Some(Some(false));
        svc.mark_read(&actor, Uuid::now_v7()).await.unwrap();
        assert!(bus.0.lock().unwrap().is_empty());
        *svc.repo.read.lock().unwrap() = Some(Some(true));
        svc.mark_read(&actor, Uuid::now_v7()).await.unwrap();
        assert_eq!(
            bus.0.lock().unwrap().as_slice(),
            [NotificationEvent::Read {
                user_id: actor.user_id().unwrap()
            }]
        );
        assert_eq!(svc.mark_all_read(&actor).await.unwrap().updated, 0);
        assert_eq!(bus.0.lock().unwrap().len(), 1);
        assert!(matches!(
            svc.unread_count(&Actor::System).await,
            Err(AppError::Unauthorized(_))
        ));
    }

    #[tokio::test]
    async fn backlog_asks_for_reload_when_too_far_behind() {
        let bus = FakeBus::default();
        let user = Uuid::now_v7();
        let svc = NotificationService::new(
            FakeInbox {
                since: 3,
                ..Default::default()
            },
            &bus,
        );
        assert!(matches!(
            svc.backlog(user, Uuid::now_v7()).await.unwrap(),
            Backlog::Items(items) if items.len() == 3
        ));
        let svc = NotificationService::new(
            FakeInbox {
                since: 80,
                ..Default::default()
            },
            &bus,
        );
        assert_eq!(
            svc.backlog(user, Uuid::now_v7()).await.unwrap(),
            Backlog::TooMany
        );
    }

    #[tokio::test]
    async fn preferences_only_cover_types_the_user_receives() {
        let bus = FakeBus::default();
        let svc = NotificationService::new(FakeInbox::default(), &bus);
        let actor = qc_user();

        let list = svc.preferences(&actor).await.unwrap();
        let kinds: Vec<_> = list.iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            [
                NotificationType::LotQcPending,
                NotificationType::LotRetestDue,
                NotificationType::QualityPendingReview
            ]
        );
        assert!(list[0].email_enabled && list[0].email_default);

        let off = |kind| NotificationPreferenceItem {
            kind,
            email_enabled: false,
        };
        let list = svc
            .set_preferences(
                &actor,
                UpdateNotificationPreferencesRequest {
                    items: vec![off(NotificationType::LotQcPending)],
                },
            )
            .await
            .unwrap();
        assert!(!list[0].email_enabled);
        assert!(list[0].email_default);

        for items in [
            vec![off(NotificationType::PoConfirmed)],
            vec![
                off(NotificationType::LotQcPending),
                off(NotificationType::LotQcPending),
            ],
        ] {
            assert!(matches!(
                svc.set_preferences(&actor, UpdateNotificationPreferencesRequest { items })
                    .await,
                Err(AppError::Validation(_))
            ));
        }
    }
}
