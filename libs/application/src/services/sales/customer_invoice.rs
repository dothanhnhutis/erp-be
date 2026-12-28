use chrono::NaiveDate;
use domain::{
    entities::{
        currency::Currency,
        customer_invoice::{CustomerInvoiceKind, CustomerInvoiceLineType, CustomerInvoiceStatus},
    },
    permissions::{
        CustomerInvoiceCreate, CustomerInvoiceDelete, CustomerInvoicePost, CustomerInvoiceUpdate,
        CustomerInvoiceView,
    },
    repositories::customer_invoice::{
        CustomerInvoiceLinePatch, CustomerInvoiceLineRejection, CustomerInvoiceLineTarget,
        CustomerInvoicePatch, CustomerInvoiceRepo, CustomerInvoiceWrite, NewCustomerInvoice,
        NewCustomerInvoiceLine, NewSettlement, SettlementRejection,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{changed_text, export::customer_invoice_columns, new_text};
use crate::{
    authz::{Actor, Granted},
    dto::{
        customer_invoice::{
            CreateCustomerInvoiceRequest, CreditableLineResponse, CreditableQuery,
            CustomerInvoiceDetailResponse, CustomerInvoiceLineRequest, CustomerInvoiceListQuery,
            CustomerInvoiceResponse, InvoiceableLineResponse, InvoiceableQuery,
            MAX_PREFILL_DOCUMENTS, MAX_SETTLEMENTS, SettleCreditNoteRequest,
            UpdateCustomerInvoiceLineRequest, UpdateCustomerInvoiceRequest,
        },
        line_order::ReorderLinesRequest,
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        sales::{ReasonRequest, RevisionRequest},
    },
    errors::{AppError, LINES_CHANGED, VND_RATE_MUST_BE_ONE},
    excel::{ExportFile, export_list},
    services::{
        master_data::{check_decimal, normalize_optional_text},
        purchasing::purchase_order::{
            INVALID_EXCHANGE_RATE, INVALID_QTY, INVALID_UNIT_PRICE, MONEY_LIMIT, PRICE_LIMIT,
            QTY_LIMIT, RATE_LIMIT, TOO_MANY_LINES, USD_RATE_REQUIRED, check_line_amount, check_vat,
        },
        sales::sales_order::{SO_CUSTOMER_INACTIVE, SO_CUSTOMER_NOT_FOUND},
        stock::{check_date_range, doc_status_label, today_vn},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const CI_NOT_FOUND: &str = "Không tìm thấy hoá đơn bán";
pub const CI_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong hoá đơn bán";
pub const CI_STALE: &str =
    "Hoá đơn đã được người khác sửa sau khi bạn mở; hãy tải lại để xem bản mới";
pub const CI_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới lập, ghi sổ hoặc huỷ hoá đơn bán";
pub const CI_NUMBER_REQUIRED: &str = "Vui lòng nhập ký hiệu và số hoá đơn trước khi ghi sổ";
pub const CI_NUMBER_TOO_LONG: &str = "Số hoá đơn tối đa 50 ký tự";
pub const CI_SERIES_TOO_LONG: &str = "Ký hiệu hoá đơn tối đa 20 ký tự";
pub const CI_SERIES_WITHOUT_NUMBER: &str = "Có ký hiệu thì phải có số hoá đơn";
pub const CI_DATE_IN_FUTURE: &str = "Ngày hoá đơn không được sau hôm nay";
pub const CI_DUE_BEFORE_INVOICE: &str = "Hạn thanh toán không được trước ngày hoá đơn";
pub const CI_DUPLICATE_NUMBER: &str = "Ký hiệu và số hoá đơn này đã dùng cho hoá đơn khác";
pub const CI_ORIGINAL_REQUIRED: &str = "Hoá đơn điều chỉnh giảm cần chọn hoá đơn gốc";
pub const CI_ORIGINAL_NOT_ALLOWED: &str = "Chỉ hoá đơn điều chỉnh giảm mới có hoá đơn gốc";
pub const CI_ORIGINAL_NOT_FOUND: &str = "Không tìm thấy hoá đơn gốc";
pub const CI_ORIGINAL_NOT_INVOICE: &str = "Hoá đơn gốc phải là hoá đơn bán";
pub const CI_ORIGINAL_OTHER_CUSTOMER: &str = "Hoá đơn gốc thuộc khách hàng khác";
pub const CI_AMOUNT_ONLY_OPENING: &str = "Chỉ số dư nợ đầu kỳ mới nhập số tiền trực tiếp";
pub const CI_INVALID_AMOUNT: &str = "Số tiền phải lớn hơn 0, tối đa 2 chữ số thập phân";
pub const CI_OPENING_NO_LINES: &str = "Số dư nợ đầu kỳ không có dòng hàng";
pub const CI_ISSUES_ONLY_INVOICE: &str = "Chỉ hoá đơn bán mới điền sẵn từ phiếu xuất";
pub const CI_RETURNS_ONLY_CREDIT: &str =
    "Chỉ hoá đơn điều chỉnh giảm mới điền sẵn từ phiếu khách trả hàng";
pub const CI_PREFILL_WITH_LINES: &str =
    "Điền sẵn từ phiếu thì không gửi kèm dòng; thêm / sửa dòng sau khi tạo hoá đơn";
pub const CI_TOO_MANY_DOCUMENTS: &str = "Tối đa 50 phiếu mỗi lần điền sẵn";
pub const CI_ISSUE_NOT_FOUND: &str = "Có phiếu xuất không tồn tại";
pub const CI_RETURN_NOT_FOUND: &str = "Có phiếu khách trả hàng không tồn tại";
pub const CI_NOTHING_TO_INVOICE: &str =
    "Các phiếu đã được lập hoá đơn đủ, không còn gì để lập hoá đơn";
pub const CI_MIXED_CURRENCIES: &str = "Các đơn bán dùng nhiều loại tiền khác nhau; hãy chọn \
     phiếu xuất cùng loại tiền hoặc gửi kèm currency";
pub const CI_CURRENCY_LOCKED: &str = "Chỉ đổi được loại tiền khi hoá đơn chưa có dòng";
pub const CI_LINE_TARGET_INVALID: &str = "Dòng hàng chỉ gửi issue_line_id (hoá đơn bán) hoặc \
     return_line_id (điều chỉnh giảm), không gửi description; dòng khác gửi line_type OTHER \
     và description";
pub const CI_OTHER_PRICE_REQUIRED: &str = "Dòng khác cần đơn giá";
pub const CI_DESCRIPTION_REQUIRED: &str = "Dòng khác cần nội dung (tối đa 255 ký tự)";
pub const CI_NO_LINES: &str = "Hoá đơn chưa có dòng nào";
pub const CI_ZERO_TOTAL: &str = "Tổng tiền phải lớn hơn 0 mới ghi sổ được";
pub const CI_REASON_REQUIRED: &str = "Vui lòng nhập lý do huỷ (tối đa 500 ký tự)";
pub const CI_SETTLEMENT_AMOUNT: &str = "Số tiền cấn trừ phải lớn hơn 0, tối đa 2 chữ số thập phân";
pub const CI_SETTLEMENT_COUNT: &str = "Cần từ 1 đến 200 khoản cấn trừ";
pub const CI_CREDITABLE_NOT_POSTED: &str = "Chỉ lập điều chỉnh giảm cho hoá đơn bán đã ghi sổ";

const SERIES_MAX_CHARS: usize = 20;
const NUMBER_MAX_CHARS: usize = 50;
const DESCRIPTION_MAX_CHARS: usize = 255;

#[derive(Debug, Clone, Copy)]
enum Op {
    Create,
    Update,
    Delete,
    EditLines,
    Post,
    Cancel,
    Settle,
    Creditable,
}

pub(crate) fn kind_label(kind: CustomerInvoiceKind) -> &'static str {
    match kind {
        CustomerInvoiceKind::Invoice => "Hoá đơn bán",
        CustomerInvoiceKind::CreditNote => "Hoá đơn điều chỉnh giảm",
        CustomerInvoiceKind::Opening => "Số dư nợ đầu kỳ",
    }
}

pub(crate) fn status_label(status: CustomerInvoiceStatus) -> &'static str {
    match status {
        CustomerInvoiceStatus::Draft => "nháp",
        CustomerInvoiceStatus::Posted => "đã ghi sổ",
        CustomerInvoiceStatus::Cancelled => "đã huỷ",
    }
}

fn wrong_status(op: Op, status: CustomerInvoiceStatus) -> AppError {
    let label = status_label(status);
    AppError::Conflict(match op {
        Op::Create | Op::Update => {
            format!("Chỉ sửa được hoá đơn nháp (hoá đơn đang ở trạng thái {label})")
        }
        Op::Delete => format!(
            "Chỉ xoá được hoá đơn nháp (hoá đơn đang ở trạng thái {label}); hoá đơn đã ghi sổ hãy huỷ"
        ),
        Op::EditLines => {
            format!("Chỉ sửa được dòng của hoá đơn nháp (hoá đơn đang ở trạng thái {label})")
        }
        Op::Post => format!("Chỉ ghi sổ được hoá đơn nháp (hoá đơn đang ở trạng thái {label})"),
        Op::Cancel => format!(
            "Chỉ huỷ được hoá đơn đã ghi sổ (hoá đơn đang ở trạng thái {label}); hoá đơn nháp hãy xoá"
        ),
        Op::Settle | Op::Creditable => format!(
            "Chỉ cấn trừ được hoá đơn điều chỉnh giảm đã ghi sổ (hoá đơn đang ở trạng thái {label})"
        ),
    })
}

fn wrong_kind(op: Op, kind: CustomerInvoiceKind) -> AppError {
    let label = kind_label(kind);
    match op {
        Op::EditLines => AppError::Conflict(format!("{label} không có dòng hàng")),
        Op::Settle => AppError::Conflict(format!(
            "Chỉ hoá đơn điều chỉnh giảm mới cấn trừ được ({label} không cấn trừ)"
        )),
        _ => AppError::Validation(match kind {
            CustomerInvoiceKind::CreditNote => {
                "Hoá đơn điều chỉnh giảm theo tiền tệ, tỉ giá của hoá đơn gốc và lấy số tiền từ \
                 các dòng"
                    .to_owned()
            }
            _ => format!("{label} lấy số tiền từ các dòng, không nhập số tiền trực tiếp"),
        }),
    }
}

fn line_reason(r: &CustomerInvoiceLineRejection) -> String {
    use CustomerInvoiceLineRejection as R;
    match r {
        R::IssueLineNotFound => "dòng phiếu xuất không tồn tại".into(),
        R::IssueNotPosted {
            issue_number,
            status,
        } => format!(
            "phiếu xuất {issue_number} đang ở trạng thái {}, chỉ lập hoá đơn cho phiếu đã ghi sổ",
            doc_status_label(*status)
        ),
        R::NotASale { issue_number } => {
            format!("phiếu xuất {issue_number} không phải phiếu xuất bán")
        }
        R::OtherCustomer { doc_number } => format!("phiếu {doc_number} của khách hàng khác"),
        R::CurrencyMismatch {
            so_number,
            currency,
        } => format!(
            "đơn bán {so_number} dùng tiền {}, khác loại tiền của hoá đơn",
            currency.as_str()
        ),
        R::DuplicateIssueLine {
            issue_number,
            line_no,
        } => format!("dòng {line_no} của phiếu xuất {issue_number} đã có trong hoá đơn"),
        R::OverInvoiced {
            issue_number,
            line_no,
            remaining,
            uom_code,
        } => format!(
            "vượt lượng đã giao của {issue_number} dòng {line_no} (còn lập hoá đơn được \
             {remaining} {uom_code})"
        ),
        R::ReturnLineNotFound => "dòng phiếu khách trả hàng không tồn tại".into(),
        R::ReturnNotPosted {
            return_number,
            status,
        } => format!(
            "phiếu trả hàng {return_number} đang ở trạng thái {}, chỉ điều chỉnh cho phiếu đã \
             ghi sổ",
            doc_status_label(*status)
        ),
        R::NotInOriginal {
            return_number,
            line_no,
        } => format!(
            "dòng {line_no} của phiếu trả hàng {return_number} không thuộc hàng đã lập trong \
             hoá đơn gốc"
        ),
        R::DuplicateReturnLine {
            return_number,
            line_no,
        } => format!("dòng {line_no} của phiếu trả hàng {return_number} đã có trong hoá đơn"),
        R::OverCredited {
            return_number,
            line_no,
            remaining,
            uom_code,
        } => format!(
            "vượt lượng trả hoặc lượng đã lập hoá đơn gốc của {return_number} dòng {line_no} \
             (còn điều chỉnh được {remaining} {uom_code})"
        ),
        R::WrongTarget => CI_LINE_TARGET_INVALID.into(),
        R::DescriptionNotAllowed => {
            "dòng hàng không có nội dung riêng (hàng lấy theo phiếu xuất / phiếu trả)".into()
        }
    }
}

fn settlement_reason(r: &SettlementRejection) -> String {
    use SettlementRejection as R;
    match r {
        R::InvoiceNotFound => "hoá đơn không tồn tại".into(),
        R::Duplicate { invoice_number } => format!("hoá đơn {invoice_number} bị lặp"),
        R::NotDebt { invoice_number } => {
            format!("{invoice_number} không phải hoá đơn bán hoặc số dư nợ đầu kỳ")
        }
        R::NotPosted {
            invoice_number,
            status,
        } => format!(
            "hoá đơn {invoice_number} đang ở trạng thái {}",
            status_label(*status)
        ),
        R::OtherCustomer { invoice_number } => {
            format!("hoá đơn {invoice_number} của khách hàng khác")
        }
        R::CurrencyMismatch {
            invoice_number,
            currency,
        } => format!(
            "hoá đơn {invoice_number} dùng tiền {}, khác loại tiền",
            currency.as_str()
        ),
        R::OverOutstanding {
            invoice_number,
            outstanding,
        } => format!("vượt số còn nợ của hoá đơn {invoice_number} (còn nợ {outstanding})"),
    }
}

fn numbered<T>(rejected: &[(i32, T)], reason: impl Fn(&T) -> String) -> String {
    rejected
        .iter()
        .map(|(no, r)| match no {
            0 => reason(r),
            no => format!("Dòng {no}: {}", reason(r)),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn map_write<T>(written: CustomerInvoiceWrite<T>, op: Op) -> Result<T, AppError> {
    use CustomerInvoiceWrite as W;
    match written {
        W::Done(value) => Ok(value),
        W::NotFound => Err(AppError::NotFound(CI_NOT_FOUND.into())),
        W::LineNotFound => Err(AppError::NotFound(CI_LINE_NOT_FOUND.into())),
        W::LinesChanged => Err(AppError::Conflict(LINES_CHANGED.into())),
        W::Stale => Err(AppError::Stale(CI_STALE.into())),
        W::WrongStatus(status) => Err(wrong_status(op, status)),
        W::WrongKind(kind) => Err(wrong_kind(op, kind)),
        W::CustomerNotFound => Err(AppError::Validation(SO_CUSTOMER_NOT_FOUND.into())),
        W::CustomerInactive => Err(AppError::Conflict(SO_CUSTOMER_INACTIVE.into())),
        W::OriginalNotFound => Err(match op {
            Op::Creditable => AppError::NotFound(CI_NOT_FOUND.into()),
            _ => AppError::Validation(CI_ORIGINAL_NOT_FOUND.into()),
        }),
        W::OriginalNotPosted(status) => Err(AppError::Conflict(format!(
            "{} (hoá đơn gốc đang ở trạng thái {})",
            CI_CREDITABLE_NOT_POSTED,
            status_label(status)
        ))),
        W::OriginalNotInvoice => Err(AppError::Validation(CI_ORIGINAL_NOT_INVOICE.into())),
        W::OriginalOtherCustomer => Err(AppError::Validation(CI_ORIGINAL_OTHER_CUSTOMER.into())),
        W::OriginalCurrency {
            currency,
            exchange_rate,
        } => Err(AppError::Validation(format!(
            "Hoá đơn điều chỉnh giảm phải cùng tiền tệ và tỉ giá với hoá đơn gốc ({}, tỉ giá \
             {exchange_rate})",
            currency.as_str()
        ))),
        W::LinesRejected(rejected) => Err(AppError::Validation(numbered(&rejected, line_reason))),
        W::IssueNotFound => Err(AppError::Validation(CI_ISSUE_NOT_FOUND.into())),
        W::ReturnNotFound => Err(AppError::Validation(CI_RETURN_NOT_FOUND.into())),
        W::NothingToInvoice => Err(AppError::Conflict(CI_NOTHING_TO_INVOICE.into())),
        W::MixedCurrencies => Err(AppError::Validation(CI_MIXED_CURRENCIES.into())),
        W::ExchangeRateRequired => Err(AppError::Validation(USD_RATE_REQUIRED.into())),
        W::CurrencyLocked => Err(AppError::Conflict(CI_CURRENCY_LOCKED.into())),
        W::NumberRequired => Err(AppError::Validation(CI_NUMBER_REQUIRED.into())),
        W::NoLines => Err(AppError::Validation(CI_NO_LINES.into())),
        W::ZeroTotal => Err(AppError::Validation(CI_ZERO_TOTAL.into())),
        W::HasReceipts(numbers) => Err(AppError::Conflict(format!(
            "Hoá đơn đã có phiếu thu ({}); trả lại hoặc huỷ phiếu thu trước rồi mới huỷ hoá đơn",
            numbers.join(", ")
        ))),
        W::HasCreditNotes(numbers) => Err(AppError::Conflict(format!(
            "Hoá đơn còn hoá đơn điều chỉnh giảm / cấn trừ ({}); huỷ hoặc xoá các hoá đơn đó \
             trước rồi mới huỷ hoá đơn",
            numbers.join(", ")
        ))),
        W::SettlementsExceed {
            requested,
            available,
        } => Err(AppError::Validation(format!(
            "Tổng cấn trừ {requested} vượt phần còn dư của hoá đơn điều chỉnh ({available})"
        ))),
        W::SettlementsRejected(rejected) => {
            Err(AppError::Validation(numbered(&rejected, settlement_reason)))
        }
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(CI_USER_REQUIRED.into()))
}

fn rate(value: Option<Decimal>) -> Result<Option<Decimal>, AppError> {
    value
        .map(|r| check_decimal(r, RATE_LIMIT, INVALID_EXCHANGE_RATE))
        .transpose()
}

fn check_currency(currency: Option<Currency>, rate: Option<Decimal>) -> Result<(), AppError> {
    match (currency, rate) {
        (Some(Currency::Vnd), Some(r)) if r != Decimal::ONE => {
            Err(AppError::Validation(VND_RATE_MUST_BE_ONE.into()))
        }
        _ => Ok(()),
    }
}

fn amount(value: Decimal) -> Result<Decimal, AppError> {
    let value = check_decimal(value, MONEY_LIMIT, CI_INVALID_AMOUNT)?;
    if value.is_zero() {
        return Err(AppError::Validation(CI_INVALID_AMOUNT.into()));
    }
    Ok(value)
}

fn check_invoice_date(date: NaiveDate) -> Result<NaiveDate, AppError> {
    if date > today_vn() {
        return Err(AppError::Validation(CI_DATE_IN_FUTURE.into()));
    }
    Ok(date)
}

fn bounded(text: Option<String>, max: usize, message: &str) -> Result<Option<String>, AppError> {
    match text {
        Some(t) if t.chars().count() > max => Err(AppError::Validation(message.into())),
        other => Ok(other),
    }
}

fn series(text: &Option<String>) -> Result<Option<String>, AppError> {
    bounded(new_text(text), SERIES_MAX_CHARS, CI_SERIES_TOO_LONG)
}

fn number(text: &Option<String>) -> Result<Option<String>, AppError> {
    bounded(new_text(text), NUMBER_MAX_CHARS, CI_NUMBER_TOO_LONG)
}

fn amounts(
    qty: Decimal,
    unit_price: Option<Decimal>,
    vat: Option<Decimal>,
) -> Result<(Decimal, Option<Decimal>, Option<Decimal>), AppError> {
    let qty = check_decimal(qty, QTY_LIMIT, INVALID_QTY)?;
    let unit_price = unit_price
        .map(|p| check_decimal(p, PRICE_LIMIT, INVALID_UNIT_PRICE))
        .transpose()?;
    let vat = vat.map(check_vat).transpose()?;
    if let Some(price) = unit_price {
        check_line_amount(qty, price, vat.unwrap_or_default())?;
    }
    Ok((qty, unit_price, vat))
}

fn new_line(req: CustomerInvoiceLineRequest) -> Result<NewCustomerInvoiceLine, AppError> {
    let description = req.description.as_deref().and_then(normalize_optional_text);
    let goods = matches!(req.line_type, None | Some(CustomerInvoiceLineType::Goods));
    let target = match (req.issue_line_id, req.return_line_id, description) {
        (Some(id), None, None) if goods => CustomerInvoiceLineTarget::IssueLine(id),
        (None, Some(id), None) if goods => CustomerInvoiceLineTarget::ReturnLine(id),
        (None, None, Some(d)) if req.line_type == Some(CustomerInvoiceLineType::Other) => {
            if d.chars().count() > DESCRIPTION_MAX_CHARS {
                return Err(AppError::Validation(CI_DESCRIPTION_REQUIRED.into()));
            }
            if req.unit_price.is_none() {
                return Err(AppError::Validation(CI_OTHER_PRICE_REQUIRED.into()));
            }
            CustomerInvoiceLineTarget::Other { description: d }
        }
        (None, None, None) if req.line_type == Some(CustomerInvoiceLineType::Other) => {
            return Err(AppError::Validation(CI_DESCRIPTION_REQUIRED.into()));
        }
        _ => return Err(AppError::Validation(CI_LINE_TARGET_INVALID.into())),
    };
    let (qty, unit_price, vat_rate_pct) = amounts(req.qty, req.unit_price, req.vat_rate_pct)?;
    Ok(NewCustomerInvoiceLine {
        target,
        qty,
        unit_price,
        vat_rate_pct,
        notes: new_text(&req.notes),
    })
}

fn check_kind_fields(req: &CreateCustomerInvoiceRequest) -> Result<(), AppError> {
    let kind = req.kind;
    if kind == CustomerInvoiceKind::CreditNote && req.original_invoice_id.is_none() {
        return Err(AppError::Validation(CI_ORIGINAL_REQUIRED.into()));
    }
    if kind != CustomerInvoiceKind::CreditNote && req.original_invoice_id.is_some() {
        return Err(AppError::Validation(CI_ORIGINAL_NOT_ALLOWED.into()));
    }
    if kind != CustomerInvoiceKind::Opening && req.amount.is_some() {
        return Err(AppError::Validation(CI_AMOUNT_ONLY_OPENING.into()));
    }
    if kind == CustomerInvoiceKind::Opening && !req.lines.is_empty() {
        return Err(AppError::Validation(CI_OPENING_NO_LINES.into()));
    }
    if kind != CustomerInvoiceKind::Invoice && !req.issue_ids.is_empty() {
        return Err(AppError::Validation(CI_ISSUES_ONLY_INVOICE.into()));
    }
    if kind != CustomerInvoiceKind::CreditNote && !req.return_ids.is_empty() {
        return Err(AppError::Validation(CI_RETURNS_ONLY_CREDIT.into()));
    }
    let prefill = req.issue_ids.len().max(req.return_ids.len());
    if prefill > 0 && !req.lines.is_empty() {
        return Err(AppError::Validation(CI_PREFILL_WITH_LINES.into()));
    }
    if prefill > MAX_PREFILL_DOCUMENTS {
        return Err(AppError::Validation(CI_TOO_MANY_DOCUMENTS.into()));
    }
    if req.lines.len() > MAX_LINES_PER_REQUEST {
        return Err(AppError::Validation(TOO_MANY_LINES.into()));
    }
    Ok(())
}

pub struct CustomerInvoiceService<R: CustomerInvoiceRepo> {
    repo: R,
}

impl<R: CustomerInvoiceRepo> CustomerInvoiceService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<CustomerInvoiceView>,
        query: CustomerInvoiceListQuery,
    ) -> Result<Page<CustomerInvoiceResponse>, AppError> {
        check_date_range(query.date_from, query.date_to)?;
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn export(
        &self,
        _granted: Granted<CustomerInvoiceView>,
        query: CustomerInvoiceListQuery,
    ) -> Result<ExportFile, AppError> {
        check_date_range(query.date_from, query.date_to)?;
        let (filter, _) = query.into_filter();
        export_list(
            "hoa-don-ban",
            "Hoá đơn bán",
            customer_invoice_columns(),
            |page| self.repo.list(&filter, page),
        )
        .await
    }

    pub async fn get(
        &self,
        _granted: Granted<CustomerInvoiceView>,
        id: Uuid,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(CI_NOT_FOUND.into()))
    }

    pub async fn invoiceable(
        &self,
        _granted: Granted<CustomerInvoiceView>,
        query: InvoiceableQuery,
    ) -> Result<Page<InvoiceableLineResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.repo.invoiceable(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn creditable(
        &self,
        _granted: Granted<CustomerInvoiceView>,
        query: CreditableQuery,
    ) -> Result<Vec<CreditableLineResponse>, AppError> {
        let lines = map_write(
            self.repo.creditable(query.invoice_id).await?,
            Op::Creditable,
        )?;
        Ok(lines.into_iter().map(Into::into).collect())
    }

    pub async fn create(
        &self,
        _granted: Granted<CustomerInvoiceCreate>,
        actor: &Actor,
        req: CreateCustomerInvoiceRequest,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        check_kind_fields(&req)?;
        let invoice_date = check_invoice_date(req.invoice_date)?;
        if req.due_date.is_some_and(|d| d < invoice_date) {
            return Err(AppError::Validation(CI_DUE_BEFORE_INVOICE.into()));
        }
        let exchange_rate = rate(req.exchange_rate)?;
        check_currency(req.currency, exchange_rate)?;
        if req.kind == CustomerInvoiceKind::Opening
            && req.currency == Some(Currency::Usd)
            && exchange_rate.is_none()
        {
            return Err(AppError::Validation(USD_RATE_REQUIRED.into()));
        }
        let series = series(&req.series)?;
        let number = number(&req.number)?;
        if series.is_some() && number.is_none() {
            return Err(AppError::Validation(CI_SERIES_WITHOUT_NUMBER.into()));
        }
        let invoice = NewCustomerInvoice {
            kind: req.kind,
            customer_id: req.customer_id,
            original_invoice_id: req.original_invoice_id,
            series,
            number,
            invoice_date,
            due_date: req.due_date,
            currency: req.currency,
            exchange_rate,
            amount: req.amount.map(amount).transpose()?,
            notes: new_text(&req.notes),
            created_by,
            issue_ids: req.issue_ids,
            return_ids: req.return_ids,
            lines: req
                .lines
                .into_iter()
                .map(new_line)
                .collect::<Result<_, _>>()?,
        };
        let detail = map_write(
            self.repo.create(invoice, &actor.audit_id()).await?,
            Op::Create,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), invoice_id = %detail.invoice.id,
            invoice_number = %detail.invoice.invoice_number, kind = detail.invoice.kind.as_str(),
            lines = detail.lines.len(), "đã tạo hoá đơn bán"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<CustomerInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateCustomerInvoiceRequest,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        let exchange_rate = rate(req.exchange_rate)?;
        check_currency(req.currency, exchange_rate)?;
        let patch = CustomerInvoicePatch {
            series: req.series.as_ref().map(series).transpose()?,
            number: req.number.as_ref().map(number).transpose()?,
            invoice_date: req.invoice_date.map(check_invoice_date).transpose()?,
            due_date: req.due_date,
            currency: req.currency,
            exchange_rate,
            amount: req.amount.map(amount).transpose()?,
            notes: changed_text(&req.notes),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update(id, req.revision, patch, &actor.audit_id())
                .await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã sửa hoá đơn bán");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<CustomerInvoiceDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã xoá hoá đơn bán nháp");
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<CustomerInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        req: CustomerInvoiceLineRequest,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo.add_line(id, line, &actor.audit_id()).await?,
            Op::EditLines,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã thêm dòng hoá đơn bán");
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<CustomerInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        line_id: Uuid,
        req: UpdateCustomerInvoiceLineRequest,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        let qty = req
            .qty
            .map(|q| check_decimal(q, QTY_LIMIT, INVALID_QTY))
            .transpose()?;
        let unit_price = req
            .unit_price
            .map(|p| check_decimal(p, PRICE_LIMIT, INVALID_UNIT_PRICE))
            .transpose()?;
        let vat_rate_pct = req.vat_rate_pct.map(check_vat).transpose()?;
        if let (Some(q), Some(p)) = (qty, unit_price) {
            check_line_amount(q, p, vat_rate_pct.unwrap_or_default())?;
        }
        let description = match req.description.as_deref() {
            None => None,
            Some(d) => match normalize_optional_text(d) {
                Some(d) if d.chars().count() <= DESCRIPTION_MAX_CHARS => Some(d),
                _ => return Err(AppError::Validation(CI_DESCRIPTION_REQUIRED.into())),
            },
        };
        let patch = CustomerInvoiceLinePatch {
            qty,
            unit_price,
            vat_rate_pct,
            description,
            notes: changed_text(&req.notes),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update_line(id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), invoice_id = %id, %line_id, "đã sửa dòng hoá đơn bán"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<CustomerInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), invoice_id = %id, %line_id, "đã xoá dòng hoá đơn bán"
        );
        Ok(())
    }

    pub async fn reorder_lines(
        &self,
        _granted: Granted<CustomerInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        req: ReorderLinesRequest,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .reorder_lines(id, req.line_ids, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), invoice_id = %id,
            "đã sắp xếp lại dòng hoá đơn bán"
        );
        Ok(detail.into())
    }

    pub async fn post(
        &self,
        _granted: Granted<CustomerInvoicePost>,
        actor: &Actor,
        id: Uuid,
        req: RevisionRequest,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .post(id, req.revision, user, &actor.audit_id())
                .await?,
            Op::Post,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã ghi sổ hoá đơn bán");
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<CustomerInvoicePost>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CI_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã huỷ hoá đơn bán");
        Ok(detail.into())
    }

    pub async fn settle(
        &self,
        _granted: Granted<CustomerInvoicePost>,
        actor: &Actor,
        id: Uuid,
        req: SettleCreditNoteRequest,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        user_id(actor)?;
        if req.allocations.is_empty() || req.allocations.len() > MAX_SETTLEMENTS {
            return Err(AppError::Validation(CI_SETTLEMENT_COUNT.into()));
        }
        let allocations = req
            .allocations
            .into_iter()
            .map(|a| {
                let amount = check_decimal(a.amount, MONEY_LIMIT, CI_SETTLEMENT_AMOUNT)?;
                if amount.is_zero() {
                    return Err(AppError::Validation(CI_SETTLEMENT_AMOUNT.into()));
                }
                Ok(NewSettlement {
                    invoice_id: a.invoice_id,
                    amount,
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        let detail = map_write(
            self.repo
                .settle(id, req.revision, allocations, &actor.audit_id())
                .await?,
            Op::Settle,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), invoice_id = %id, "đã cấn trừ hoá đơn điều chỉnh giảm"
        );
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::customer_invoice::{
            CreditableLine, CustomerInvoiceDetail, CustomerInvoiceRecord, InvoiceableLine,
        },
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            customer_invoice::{CustomerInvoiceFilter, InvoiceableFilter},
        },
    };
    use serde_json::{Value, json};

    use super::*;

    #[derive(Default)]
    struct FakeInvoices {
        created: Mutex<Vec<NewCustomerInvoice>>,
        patches: Mutex<Vec<CustomerInvoicePatch>>,
        settled: Mutex<Vec<Vec<NewSettlement>>>,
    }

    impl CustomerInvoiceRepo for FakeInvoices {
        async fn list(
            &self,
            _: &CustomerInvoiceFilter,
            _: PageRequest,
        ) -> Result<Paged<CustomerInvoiceRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<CustomerInvoiceDetail>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            invoice: NewCustomerInvoice,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError> {
            self.created.lock().unwrap().push(invoice);
            Ok(CustomerInvoiceWrite::LinesRejected(vec![
                (
                    1,
                    CustomerInvoiceLineRejection::OverInvoiced {
                        issue_number: "XK2612-0001".into(),
                        line_no: 2,
                        remaining: Decimal::new(15, 1),
                        uom_code: "KG".into(),
                    },
                ),
                (0, CustomerInvoiceLineRejection::IssueLineNotFound),
            ]))
        }
        async fn update(
            &self,
            _: Uuid,
            _: i32,
            patch: CustomerInvoicePatch,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(CustomerInvoiceWrite::Stale)
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<CustomerInvoiceWrite<()>, RepoError> {
            Ok(CustomerInvoiceWrite::WrongStatus(
                CustomerInvoiceStatus::Posted,
            ))
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewCustomerInvoiceLine,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError> {
            Ok(CustomerInvoiceWrite::WrongKind(
                CustomerInvoiceKind::Opening,
            ))
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: CustomerInvoiceLinePatch,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError> {
            unreachable!()
        }
        async fn delete_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<()>, RepoError> {
            unreachable!()
        }
        async fn reorder_lines(
            &self,
            _: Uuid,
            _: Vec<Uuid>,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError> {
            unreachable!()
        }
        async fn post(
            &self,
            _: Uuid,
            _: i32,
            _: Uuid,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError> {
            Ok(CustomerInvoiceWrite::NumberRequired)
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError> {
            Ok(CustomerInvoiceWrite::HasReceipts(vec![
                "PT2612-0001".into(),
            ]))
        }
        async fn settle(
            &self,
            _: Uuid,
            _: i32,
            allocations: Vec<NewSettlement>,
            _: &str,
        ) -> Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError> {
            self.settled.lock().unwrap().push(allocations);
            Ok(CustomerInvoiceWrite::SettlementsExceed {
                requested: Decimal::from(300),
                available: Decimal::from(200),
            })
        }
        async fn invoiceable(
            &self,
            _: &InvoiceableFilter,
            _: PageRequest,
        ) -> Result<Paged<InvoiceableLine>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn creditable(
            &self,
            _: Uuid,
        ) -> Result<CustomerInvoiceWrite<Vec<CreditableLine>>, RepoError> {
            Ok(CustomerInvoiceWrite::OriginalNotFound)
        }
    }

    fn service() -> CustomerInvoiceService<FakeInvoices> {
        CustomerInvoiceService::new(FakeInvoices::default())
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn validation(err: &AppError, want: &str) -> bool {
        matches!(err, AppError::Validation(m) if m == want)
    }

    async fn create(
        svc: &CustomerInvoiceService<FakeInvoices>,
        body: Value,
    ) -> Result<CustomerInvoiceDetailResponse, AppError> {
        let req = serde_json::from_value(body).unwrap();
        svc.create(Actor::System.require().unwrap(), &user(), req)
            .await
    }

    #[tokio::test]
    async fn create_checks_fields_by_kind() {
        let svc = service();
        let customer = Uuid::now_v7();
        let line = json!({"issue_line_id": Uuid::now_v7(), "qty": "1"});
        let cases = [
            (
                json!({"kind": "CREDIT_NOTE", "customer_id": customer, "invoice_date": "2026-12-01"}),
                CI_ORIGINAL_REQUIRED,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "original_invoice_id": Uuid::now_v7()}),
                CI_ORIGINAL_NOT_ALLOWED,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "amount": "100"}),
                CI_AMOUNT_ONLY_OPENING,
            ),
            (
                json!({"kind": "OPENING", "customer_id": customer, "invoice_date": "2026-12-01",
                       "lines": [line.clone()]}),
                CI_OPENING_NO_LINES,
            ),
            (
                json!({"kind": "OPENING", "customer_id": customer, "invoice_date": "2026-12-01",
                       "issue_ids": [Uuid::now_v7()]}),
                CI_ISSUES_ONLY_INVOICE,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "return_ids": [Uuid::now_v7()]}),
                CI_RETURNS_ONLY_CREDIT,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "issue_ids": [Uuid::now_v7()], "lines": [line.clone()]}),
                CI_PREFILL_WITH_LINES,
            ),
            (
                json!({"kind": "OPENING", "customer_id": customer, "invoice_date": "2026-12-01",
                       "amount": "0"}),
                CI_INVALID_AMOUNT,
            ),
            (
                json!({"kind": "OPENING", "customer_id": customer, "invoice_date": "2026-12-01",
                       "amount": "1.005"}),
                CI_INVALID_AMOUNT,
            ),
            (
                json!({"kind": "OPENING", "customer_id": customer, "invoice_date": "2026-12-01",
                       "amount": "10", "currency": "USD"}),
                USD_RATE_REQUIRED,
            ),
            (
                json!({"kind": "OPENING", "customer_id": customer, "invoice_date": "2026-12-01",
                       "amount": "10", "currency": "VND", "exchange_rate": "2"}),
                VND_RATE_MUST_BE_ONE,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2099-01-01"}),
                CI_DATE_IN_FUTURE,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "due_date": "2026-11-30"}),
                CI_DUE_BEFORE_INVOICE,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "series": "1C26TAA"}),
                CI_SERIES_WITHOUT_NUMBER,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "series": "x".repeat(21), "number": "1"}),
                CI_SERIES_TOO_LONG,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "lines": [{"line_type": "OTHER", "qty": "1", "unit_price": "10"}]}),
                CI_DESCRIPTION_REQUIRED,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "lines": [{"line_type": "OTHER", "description": "Phí", "qty": "1"}]}),
                CI_OTHER_PRICE_REQUIRED,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "lines": [{"issue_line_id": Uuid::now_v7(), "return_line_id": Uuid::now_v7(),
                                  "qty": "1"}]}),
                CI_LINE_TARGET_INVALID,
            ),
            (
                json!({"kind": "INVOICE", "customer_id": customer, "invoice_date": "2026-12-01",
                       "lines": [{"issue_line_id": Uuid::now_v7(), "qty": "0"}]}),
                INVALID_QTY,
            ),
        ];
        for (body, want) in cases {
            let err = create(&svc, body.clone()).await.unwrap_err();
            assert!(validation(&err, want), "{body}: {err:?}");
        }
        assert!(svc.repo.created.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn create_normalizes_and_reports_rejected_lines() {
        let svc = service();
        let body = json!({"kind": "INVOICE", "customer_id": Uuid::now_v7(),
                          "invoice_date": "2026-12-01", "series": " 1C26TAA ", "number": " 0000123 ",
                          "notes": "  ",
                          "lines": [{"issue_line_id": Uuid::now_v7(), "qty": "1.5"},
                                    {"line_type": "OTHER", "description": " Phí giao ",
                                     "qty": "1", "unit_price": "20000", "vat_rate_pct": "8"}]});
        let err = create(&svc, body).await.unwrap_err();
        let AppError::Validation(message) = err else {
            panic!("{err:?}")
        };
        assert!(message.starts_with("Dòng 1: vượt lượng đã giao của XK2612-0001 dòng 2"));
        assert!(message.contains("1.5 KG"));
        assert!(message.ends_with("; dòng phiếu xuất không tồn tại"));
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(created[0].series.as_deref(), Some("1C26TAA"));
        assert_eq!(created[0].number.as_deref(), Some("0000123"));
        assert_eq!(created[0].notes, None);
        assert_eq!(created[0].lines[0].qty, Decimal::new(15, 1));
        assert_eq!(
            created[0].lines[1].target,
            CustomerInvoiceLineTarget::Other {
                description: "Phí giao".into()
            }
        );
    }

    #[tokio::test]
    async fn update_needs_a_change_and_reports_stale() {
        let svc = service();
        let edit = |body: Value| {
            let req = serde_json::from_value(body).unwrap();
            let svc = &svc;
            async move {
                svc.update(
                    Actor::System.require().unwrap(),
                    &user(),
                    Uuid::now_v7(),
                    req,
                )
                .await
                .unwrap_err()
            }
        };
        let err = edit(json!({"revision": 1})).await;
        assert!(validation(&err, NOTHING_TO_UPDATE));
        let err = edit(json!({"revision": 1, "amount": "-1"})).await;
        assert!(validation(&err, CI_INVALID_AMOUNT));
        let err = edit(json!({"revision": 1, "number": null, "due_date": null})).await;
        assert!(matches!(err, AppError::Stale(m) if m == CI_STALE));
        let patches = svc.repo.patches.lock().unwrap();
        assert_eq!(patches[0].number, Some(None));
        assert_eq!(patches[0].due_date, Some(None));
    }

    #[tokio::test]
    async fn repo_outcomes_become_vietnamese_errors() {
        let svc = service();
        let err = svc
            .delete(Actor::System.require().unwrap(), &user(), Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(m) if m.contains("Chỉ xoá được hoá đơn nháp")));
        let err = svc
            .post(
                Actor::System.require().unwrap(),
                &user(),
                Uuid::now_v7(),
                RevisionRequest { revision: 1 },
            )
            .await
            .unwrap_err();
        assert!(validation(&err, CI_NUMBER_REQUIRED));
        let err = svc
            .cancel(
                Actor::System.require().unwrap(),
                &user(),
                Uuid::now_v7(),
                serde_json::from_value(json!({"reason": " "})).unwrap(),
            )
            .await
            .unwrap_err();
        assert!(validation(&err, CI_REASON_REQUIRED));
        let err = svc
            .cancel(
                Actor::System.require().unwrap(),
                &user(),
                Uuid::now_v7(),
                serde_json::from_value(json!({"reason": "Sai giá"})).unwrap(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(m) if m.contains("PT2612-0001")));
        let err = svc
            .add_line(
                Actor::System.require().unwrap(),
                &user(),
                Uuid::now_v7(),
                serde_json::from_value(json!({"issue_line_id": Uuid::now_v7(), "qty": "1"}))
                    .unwrap(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(m) if m == "Số dư nợ đầu kỳ không có dòng hàng"));
        let err = svc
            .creditable(
                Actor::System.require().unwrap(),
                CreditableQuery {
                    invoice_id: Uuid::now_v7(),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == CI_NOT_FOUND));
    }

    #[tokio::test]
    async fn settle_checks_amounts_and_count() {
        let svc = service();
        let settle = |body: Value| {
            let req = serde_json::from_value(body).unwrap();
            let svc = &svc;
            async move {
                svc.settle(
                    Actor::System.require().unwrap(),
                    &user(),
                    Uuid::now_v7(),
                    req,
                )
                .await
                .unwrap_err()
            }
        };
        let err = settle(json!({"revision": 1, "allocations": []})).await;
        assert!(validation(&err, CI_SETTLEMENT_COUNT));
        let err = settle(json!({"revision": 1, "allocations": [
            {"invoice_id": Uuid::now_v7(), "amount": "0"}]}))
        .await;
        assert!(validation(&err, CI_SETTLEMENT_AMOUNT));
        assert!(svc.repo.settled.lock().unwrap().is_empty());
        let err = settle(json!({"revision": 1, "allocations": [
            {"invoice_id": Uuid::now_v7(), "amount": "300"}]}))
        .await;
        assert!(matches!(err, AppError::Validation(m) if m.contains("300") && m.contains("200")));
        assert_eq!(
            svc.repo.settled.lock().unwrap()[0][0].amount,
            Decimal::from(300)
        );
    }

    #[tokio::test]
    async fn system_actor_cannot_create() {
        let svc = service();
        let req = serde_json::from_value(json!({"kind": "OPENING", "customer_id": Uuid::now_v7(),
                                                "invoice_date": "2026-12-01", "amount": "5"}))
        .unwrap();
        let err = svc
            .create(Actor::System.require().unwrap(), &Actor::System, req)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(m) if m == CI_USER_REQUIRED));
    }
}
