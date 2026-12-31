use std::collections::HashSet;

use chrono::NaiveDate;
use domain::{
    entities::{
        currency::Currency,
        einvoice::XmlIssue,
        vendor_invoice::{InvoiceLineType, InvoiceMatch, InvoiceStatus, MatchIssue},
    },
    permissions::{
        StockView, VendorInvoiceApprove, VendorInvoiceCreate, VendorInvoiceDelete,
        VendorInvoicePost, VendorInvoiceUpdate, VendorInvoiceView, codes,
    },
    repositories::{
        lot_cost::LotCostRepo,
        stock::NewCoaFile,
        vendor_invoice::{
            InvoiceFileKind, InvoiceLinePatch, InvoiceLineRejection, InvoiceLineTarget,
            InvoiceWrite, NewInvoiceLine, NewVendorInvoice, VendorInvoicePatch, VendorInvoiceRepo,
        },
    },
    storage::ObjectStorage,
};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    authz::{Actor, Granted},
    dto::{
        item_file::DocumentDownloadResponse,
        line_order::ReorderLinesRequest,
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        vendor_invoice::{
            ApplyXmlRequest, CostAdjustmentDetailResponse, CostAdjustmentListQuery,
            CostAdjustmentResponse, CreateVendorInvoiceRequest, InvoiceLineRequest,
            InvoiceMatchResponse, InvoiceReasonRequest, MAX_PREFILL_RECEIPTS,
            UninvoicedLineResponse, UninvoicedQuery, UpdateInvoiceLineRequest,
            UpdateVendorInvoiceRequest, VendorInvoiceDetailResponse, VendorInvoiceListQuery,
            VendorInvoiceResponse,
        },
    },
    errors::{AppError, LINES_CHANGED, VND_RATE_MUST_BE_ONE},
    media::{
        clean_file_name,
        coa::{self, CoaError, MAX_COA_BYTES},
        content_disposition, document_file_name, einvoice,
        xml::{self, XML_EXTENSION, XML_MIME_TYPE, XmlError},
    },
    services::{
        catalog::item_file::DOWNLOAD_TTL,
        master_data::{check_decimal, normalize_name, normalize_optional_text},
        purchasing::purchase_order::{
            INVALID_EXCHANGE_RATE, INVALID_QTY, INVALID_UNIT_PRICE, PRICE_LIMIT, QTY_LIMIT,
            RATE_LIMIT, TOO_MANY_LINES, USD_RATE_REQUIRED, VENDOR_INACTIVE, VENDOR_NOT_FOUND,
            check_line_amount, check_vat,
        },
        stock::{check_date_range, doc_status_label, today_vn},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const INVOICE_NOT_FOUND: &str = "Không tìm thấy hoá đơn nhà cung cấp";
pub const INVOICE_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong hoá đơn nhà cung cấp";
pub const COST_ADJUSTMENT_NOT_FOUND: &str = "Không tìm thấy điều chỉnh giá vốn";
pub const USER_REQUIRED: &str =
    "Chỉ người dùng đăng nhập mới lập, ghi sổ, duyệt hoặc huỷ hoá đơn nhà cung cấp";
pub const NUMBER_REQUIRED: &str = "Vui lòng nhập số hoá đơn";
pub const SERIES_TOO_LONG: &str = "Ký hiệu hoá đơn tối đa 20 ký tự";
pub const INVOICE_DATE_IN_FUTURE: &str = "Ngày hoá đơn không được sau hôm nay";
pub const DUE_BEFORE_INVOICE: &str = "Hạn thanh toán không được trước ngày hoá đơn";
pub const PREFILL_WITH_LINES: &str =
    "Điền sẵn từ phiếu nhập thì không gửi kèm dòng; thêm / sửa dòng sau khi tạo hoá đơn";
pub const TOO_MANY_RECEIPTS: &str = "Tối đa 50 phiếu nhập mỗi lần điền sẵn";
pub const LINE_TARGET_INVALID: &str = "Dòng hàng chỉ gửi gr_line_id (không gửi line_type khác \
     GOODS, không gửi description); dòng phí gửi line_type FREIGHT | OTHER và description";
pub const CHARGE_PRICE_REQUIRED: &str = "Dòng phí cần đơn giá";
pub const DESCRIPTION_REQUIRED: &str = "Dòng phí cần nội dung (tối đa 255 ký tự)";
pub const PREFILL_GR_NOT_FOUND: &str = "Có phiếu nhập không tồn tại";
pub const NOTHING_TO_INVOICE: &str =
    "Các phiếu nhập đã được lập hoá đơn đủ, không còn gì để lập hoá đơn";
pub const MIXED_CURRENCIES: &str = "Các phiếu nhập dùng nhiều loại tiền khác nhau; hãy chọn \
     phiếu nhập cùng loại tiền hoặc gửi kèm currency";
pub const CURRENCY_LOCKED: &str = "Chỉ đổi được loại tiền khi hoá đơn chưa có dòng";
pub const NO_GOODS_LINES: &str = "Hoá đơn chưa có dòng hàng nào";
pub const SELF_APPROVAL: &str = "Người duyệt phải khác người lập hoá đơn";
pub const REASON_REQUIRED: &str = "Vui lòng nhập lý do (tối đa 500 ký tự)";
pub const NO_INVOICE_FILE: &str = "Hoá đơn chưa có file PDF / ảnh";
pub const NO_XML_FILE: &str = "Hoá đơn chưa có file XML";
pub const XML_NOT_READ: &str = "Hoá đơn chưa có file XML đọc được; hãy tải lại file XML hoá đơn \
     điện tử của nhà cung cấp";
pub const XML_LINE_REPEATED: &str = "Mỗi dòng hoá đơn chỉ chọn một dòng XML";
pub const INVOICE_FILE_TOO_LARGE: &str = "File hoá đơn tối đa 20 MB";
pub const INVOICE_FILE_UNSUPPORTED: &str = "File hoá đơn chỉ nhận PDF hoặc ảnh JPG, PNG, WebP";
pub const POSTED_EDITABLE_FIELDS: &str = "Hoá đơn chờ duyệt / đã ghi sổ chỉ sửa được ngày nhận, \
     hạn thanh toán và ghi chú";
pub const COST_BELOW_ZERO: &str = "Giá vốn lô sau điều chỉnh bị âm; kiểm tra lại đơn giá hoá đơn";
pub const DUPLICATE_SUPPLIER_NUMBER: &str =
    "Nhà cung cấp này đã có hoá đơn cùng ký hiệu và số hoá đơn";
const STORAGE_FAILED: &str = "Không lưu được file, vui lòng thử lại sau";

const SERIES_MAX_CHARS: usize = 20;
const NUMBER_MAX_CHARS: usize = 50;
const DESCRIPTION_MAX_CHARS: usize = 255;

#[derive(Debug, Clone, Copy)]
enum Op {
    Create,
    Update,
    Delete,
    EditLines,
    Submit,
    Approve,
    Reject,
    Cancel,
    File,
}

pub(crate) fn status_label(status: InvoiceStatus) -> &'static str {
    match status {
        InvoiceStatus::Draft => "nháp",
        InvoiceStatus::PendingApproval => "chờ duyệt",
        InvoiceStatus::Posted => "đã ghi sổ",
        InvoiceStatus::Cancelled => "đã huỷ",
    }
}

fn wrong_status(op: Op, status: InvoiceStatus) -> AppError {
    let label = status_label(status);
    AppError::Conflict(match op {
        Op::Update if status != InvoiceStatus::Cancelled => POSTED_EDITABLE_FIELDS.to_owned(),
        Op::Create | Op::Update => format!("Hoá đơn {label} không sửa được"),
        Op::Delete => format!(
            "Chỉ xoá được hoá đơn nháp (hoá đơn đang ở trạng thái {label}); hoá đơn đã ghi sổ hãy huỷ"
        ),
        Op::EditLines => {
            format!("Chỉ sửa được dòng của hoá đơn nháp (hoá đơn đang ở trạng thái {label})")
        }
        Op::Submit => {
            format!("Chỉ gửi ghi sổ được hoá đơn nháp (hoá đơn đang ở trạng thái {label})")
        }
        Op::Approve | Op::Reject => {
            format!(
                "Chỉ duyệt / trả lại được hoá đơn chờ duyệt (hoá đơn đang ở trạng thái {label})"
            )
        }
        Op::Cancel => format!(
            "Chỉ huỷ được hoá đơn đã ghi sổ (hoá đơn đang ở trạng thái {label}); hoá đơn nháp hãy xoá"
        ),
        Op::File => format!("Hoá đơn {label} không gắn / gỡ được file"),
    })
}

fn rejection_reason(r: &InvoiceLineRejection) -> String {
    match r {
        InvoiceLineRejection::GrLineNotFound => "dòng phiếu nhập không tồn tại".into(),
        InvoiceLineRejection::GrNotPosted { gr_number, status } => format!(
            "phiếu nhập {gr_number} đang ở trạng thái {}, chỉ lập hoá đơn cho phiếu đã ghi sổ",
            doc_status_label(*status)
        ),
        InvoiceLineRejection::OtherVendor { gr_number } => {
            format!("phiếu nhập {gr_number} của nhà cung cấp khác")
        }
        InvoiceLineRejection::NotFromPo { gr_number } => format!(
            "phiếu nhập {gr_number} mua trực tiếp (không theo phiếu mua hàng): hoá đơn ghi trên \
             phiếu nhập"
        ),
        InvoiceLineRejection::CurrencyMismatch {
            gr_number,
            currency,
        } => format!(
            "phiếu nhập {gr_number} dùng tiền {}, khác loại tiền của hoá đơn",
            currency.as_str()
        ),
        InvoiceLineRejection::DuplicateGrLine { gr_number, line_no } => {
            format!("dòng {line_no} của phiếu nhập {gr_number} đã có trong hoá đơn")
        }
        InvoiceLineRejection::OverInvoiced {
            gr_number,
            line_no,
            remaining,
            uom_code,
        } => format!(
            "vượt lượng nhận của {gr_number} dòng {line_no} (còn lập hoá đơn được {remaining} \
             {uom_code})"
        ),
        InvoiceLineRejection::DescriptionNotAllowed => {
            "dòng hàng không có nội dung riêng (hàng lấy theo dòng phiếu nhập)".into()
        }
    }
}

fn blocking_reason(issue: &MatchIssue, gr_number: &str) -> Option<String> {
    Some(match issue {
        MatchIssue::GrNotPosted(status) => format!(
            "phiếu nhập {gr_number} đang ở trạng thái {}",
            doc_status_label(*status)
        ),
        MatchIssue::OtherVendor => format!("phiếu nhập {gr_number} của nhà cung cấp khác"),
        MatchIssue::NotFromPo => format!("phiếu nhập {gr_number} không theo phiếu mua hàng"),
        MatchIssue::CurrencyMismatch(c) => format!(
            "phiếu nhập {gr_number} dùng tiền {}, khác loại tiền của hoá đơn",
            c.as_str()
        ),
        MatchIssue::OverInvoiced { remaining } => {
            format!("vượt lượng nhận của {gr_number} (còn lập hoá đơn được {remaining})")
        }
        MatchIssue::PriceVariance { .. }
        | MatchIssue::PoPriceVariance { .. }
        | MatchIssue::QtyOverOrdered { .. } => return None,
    })
}

fn blocked_message(m: &InvoiceMatch) -> String {
    let reasons: Vec<String> = m
        .lines
        .iter()
        .flat_map(|l| {
            l.issues
                .iter()
                .filter_map(|i| blocking_reason(i, &l.gr_line.gr_number))
                .map(move |r| format!("Dòng {}: {r}", l.line_no))
        })
        .collect();
    format!(
        "Chưa gửi ghi sổ được (xem GET /vendor-invoices/{{id}}/match): {}",
        reasons.join("; ")
    )
}

fn xml_mismatch_message(issue: &XmlIssue) -> String {
    match issue {
        XmlIssue::Currency { invoice, xml } => format!(
            "Hoá đơn đang ghi tiền {}, file XML ghi tiền {xml}. Sửa loại tiền hoặc tải đúng file \
             XML",
            invoice.as_str()
        ),
        XmlIssue::Total { invoice, xml } => format!(
            "Tổng tiền hoá đơn ({}) khác file XML ({}). Sửa đơn giá, thuế cho khớp hoặc tải đúng \
             file XML rồi gửi lại",
            invoice.normalize(),
            xml.normalize()
        ),
        _ => "Hoá đơn khác file XML".to_owned(),
    }
}

fn map_write<T>(written: InvoiceWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        InvoiceWrite::Done(value) => Ok(value),
        InvoiceWrite::NotFound => Err(AppError::NotFound(INVOICE_NOT_FOUND.into())),
        InvoiceWrite::LineNotFound => Err(AppError::NotFound(INVOICE_LINE_NOT_FOUND.into())),
        InvoiceWrite::LinesChanged => Err(AppError::Conflict(LINES_CHANGED.into())),
        InvoiceWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        InvoiceWrite::VendorNotFound => Err(AppError::Validation(VENDOR_NOT_FOUND.into())),
        InvoiceWrite::VendorInactive => Err(AppError::Conflict(VENDOR_INACTIVE.into())),
        InvoiceWrite::LinesRejected(rejected) => Err(AppError::Validation(
            rejected
                .iter()
                .map(|(no, r)| match no {
                    0 => rejection_reason(r),
                    no => format!("Dòng {no}: {}", rejection_reason(r)),
                })
                .collect::<Vec<_>>()
                .join("; "),
        )),
        InvoiceWrite::GrNotFound => Err(AppError::Validation(PREFILL_GR_NOT_FOUND.into())),
        InvoiceWrite::NothingToInvoice => Err(AppError::Conflict(NOTHING_TO_INVOICE.into())),
        InvoiceWrite::MixedCurrencies => Err(AppError::Validation(MIXED_CURRENCIES.into())),
        InvoiceWrite::ExchangeRateRequired => Err(AppError::Validation(USD_RATE_REQUIRED.into())),
        InvoiceWrite::CurrencyLocked => Err(AppError::Conflict(CURRENCY_LOCKED.into())),
        InvoiceWrite::NoGoodsLines => Err(AppError::Validation(NO_GOODS_LINES.into())),
        InvoiceWrite::MatchBlocked(m) => Err(AppError::Conflict(blocked_message(&m))),
        InvoiceWrite::SelfApproval => Err(AppError::Forbidden(SELF_APPROVAL.into())),
        InvoiceWrite::NoFile => Err(AppError::NotFound(NO_INVOICE_FILE.into())),
        InvoiceWrite::XmlMismatch(issue) => Err(AppError::Conflict(xml_mismatch_message(&issue))),
        InvoiceWrite::XmlNotRead => Err(AppError::Conflict(XML_NOT_READ.into())),
        InvoiceWrite::XmlLinesUnusable(lines) => Err(AppError::Validation(format!(
            "Dòng XML đã chọn không có đơn giá dùng được cho dòng {}",
            lines
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ))),
        InvoiceWrite::HasPayments(payments) => Err(AppError::Conflict(format!(
            "Hoá đơn đã có phiếu chi ({}); trả lại hoặc huỷ phiếu chi trước rồi mới huỷ hoá đơn",
            payments.join(", ")
        ))),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn rate(value: Option<Decimal>) -> Result<Option<Decimal>, AppError> {
    value
        .map(|r| check_decimal(r, RATE_LIMIT, INVALID_EXCHANGE_RATE))
        .transpose()
}

fn check_invoice_date(date: NaiveDate) -> Result<NaiveDate, AppError> {
    if date > today_vn() {
        return Err(AppError::Validation(INVOICE_DATE_IN_FUTURE.into()));
    }
    Ok(date)
}

fn reason(text: &str) -> Result<String, AppError> {
    normalize_optional_text(text).ok_or_else(|| AppError::Validation(REASON_REQUIRED.into()))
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

fn new_line(req: InvoiceLineRequest) -> Result<NewInvoiceLine, AppError> {
    let description = req.description.as_deref().and_then(normalize_optional_text);
    let target = match (req.gr_line_id, req.line_type, description) {
        (Some(id), None | Some(InvoiceLineType::Goods), None) => InvoiceLineTarget::GrLine(id),
        (None, Some(t @ (InvoiceLineType::Freight | InvoiceLineType::Other)), Some(d)) => {
            if d.chars().count() > DESCRIPTION_MAX_CHARS {
                return Err(AppError::Validation(DESCRIPTION_REQUIRED.into()));
            }
            if req.unit_price.is_none() {
                return Err(AppError::Validation(CHARGE_PRICE_REQUIRED.into()));
            }
            InvoiceLineTarget::Charge {
                line_type: t,
                description: d,
            }
        }
        (None, Some(InvoiceLineType::Freight | InvoiceLineType::Other), None) => {
            return Err(AppError::Validation(DESCRIPTION_REQUIRED.into()));
        }
        _ => return Err(AppError::Validation(LINE_TARGET_INVALID.into())),
    };
    let (qty, unit_price, vat_rate_pct) = amounts(req.qty, req.unit_price, req.vat_rate_pct)?;
    Ok(NewInvoiceLine {
        target,
        qty,
        unit_price,
        vat_rate_pct,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
    })
}

fn series(text: &str) -> Result<Option<String>, AppError> {
    match normalize_optional_text(text) {
        None => Ok(None),
        Some(s) if s.chars().count() > SERIES_MAX_CHARS => {
            Err(AppError::Validation(SERIES_TOO_LONG.into()))
        }
        Some(s) => Ok(Some(s)),
    }
}

pub struct VendorInvoiceService<R, ST>
where
    R: VendorInvoiceRepo,
    ST: ObjectStorage,
{
    repo: R,
    storage: ST,
}

impl<R, ST> VendorInvoiceService<R, ST>
where
    R: VendorInvoiceRepo,
    ST: ObjectStorage,
{
    pub fn new(repo: R, storage: ST) -> Self {
        Self { repo, storage }
    }

    pub async fn list(
        &self,
        _granted: Granted<VendorInvoiceView>,
        query: VendorInvoiceListQuery,
    ) -> Result<Page<VendorInvoiceResponse>, AppError> {
        check_date_range(query.date_from, query.date_to)?;
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<VendorInvoiceView>,
        id: Uuid,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(INVOICE_NOT_FOUND.into()))
    }

    pub async fn match_lines(
        &self,
        _granted: Granted<VendorInvoiceView>,
        id: Uuid,
    ) -> Result<InvoiceMatchResponse, AppError> {
        self.repo
            .match_lines(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(INVOICE_NOT_FOUND.into()))
    }

    pub async fn uninvoiced(
        &self,
        _granted: Granted<VendorInvoiceView>,
        query: UninvoicedQuery,
    ) -> Result<Page<UninvoicedLineResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.repo.uninvoiced(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn create(
        &self,
        _granted: Granted<VendorInvoiceCreate>,
        actor: &Actor,
        req: CreateVendorInvoiceRequest,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        if !req.gr_ids.is_empty() {
            if !req.lines.is_empty() {
                return Err(AppError::Validation(PREFILL_WITH_LINES.into()));
            }
            if req.gr_ids.len() > MAX_PREFILL_RECEIPTS {
                return Err(AppError::Validation(TOO_MANY_RECEIPTS.into()));
            }
        }
        let invoice_date = check_invoice_date(req.invoice_date)?;
        if req.due_date.is_some_and(|d| d < invoice_date) {
            return Err(AppError::Validation(DUE_BEFORE_INVOICE.into()));
        }
        let exchange_rate = rate(req.exchange_rate)?;
        let currency = req
            .currency
            .or(req.gr_ids.is_empty().then_some(Currency::Vnd));
        match (currency, exchange_rate) {
            (Some(Currency::Vnd), Some(r)) if r != Decimal::ONE => {
                return Err(AppError::Validation(VND_RATE_MUST_BE_ONE.into()));
            }
            (Some(Currency::Usd), None) => {
                return Err(AppError::Validation(USD_RATE_REQUIRED.into()));
            }
            _ => {}
        }
        let invoice = NewVendorInvoice {
            vendor_id: req.vendor_id,
            series: req.series.as_deref().map(series).transpose()?.flatten(),
            number: normalize_name(&req.number, NUMBER_MAX_CHARS, NUMBER_REQUIRED)?,
            invoice_date,
            received_date: req.received_date,
            due_date: req.due_date,
            currency,
            exchange_rate,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
            prefill_gr_ids: req.gr_ids,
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
            invoice_number = %detail.invoice.invoice_number, lines = detail.lines.len(),
            "đã tạo hoá đơn nhà cung cấp"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<VendorInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateVendorInvoiceRequest,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let exchange_rate = rate(req.exchange_rate)?;
        match (req.currency, exchange_rate) {
            (Some(Currency::Vnd), Some(r)) if r != Decimal::ONE => {
                return Err(AppError::Validation(VND_RATE_MUST_BE_ONE.into()));
            }
            (Some(Currency::Usd), None) => {
                return Err(AppError::Validation(USD_RATE_REQUIRED.into()));
            }
            _ => {}
        }
        let patch = VendorInvoicePatch {
            series: req.series.as_deref().map(series).transpose()?,
            number: req
                .number
                .as_deref()
                .map(|n| normalize_name(n, NUMBER_MAX_CHARS, NUMBER_REQUIRED))
                .transpose()?,
            invoice_date: req.invoice_date.map(check_invoice_date).transpose()?,
            received_date: req.received_date,
            due_date: req.due_date,
            currency: req.currency,
            exchange_rate,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo.update(id, patch, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã sửa hoá đơn nhà cung cấp");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<VendorInvoiceDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã xoá hoá đơn nhà cung cấp nháp");
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<VendorInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        req: InvoiceLineRequest,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo.add_line(id, line, &actor.audit_id()).await?,
            Op::EditLines,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã thêm dòng hoá đơn nhà cung cấp");
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<VendorInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        line_id: Uuid,
        req: UpdateInvoiceLineRequest,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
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
                _ => return Err(AppError::Validation(DESCRIPTION_REQUIRED.into())),
            },
        };
        let patch = InvoiceLinePatch {
            qty,
            unit_price,
            vat_rate_pct,
            description,
            notes: req.notes.as_deref().map(normalize_optional_text),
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
            actor = %actor.audit_id(), invoice_id = %id, %line_id,
            "đã sửa dòng hoá đơn nhà cung cấp"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<VendorInvoiceUpdate>,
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
            actor = %actor.audit_id(), invoice_id = %id, %line_id,
            "đã xoá dòng hoá đơn nhà cung cấp"
        );
        Ok(())
    }

    pub async fn reorder_lines(
        &self,
        _granted: Granted<VendorInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        req: ReorderLinesRequest,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .reorder_lines(id, req.line_ids, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), invoice_id = %id,
            "đã sắp xếp lại dòng hoá đơn nhà cung cấp"
        );
        Ok(detail.into())
    }

    pub async fn apply_xml(
        &self,
        _granted: Granted<VendorInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        req: ApplyXmlRequest,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let mut seen = HashSet::new();
        if !req.lines.iter().all(|l| seen.insert(l.line_id)) {
            return Err(AppError::Validation(XML_LINE_REPEATED.into()));
        }
        let mapping = req
            .lines
            .iter()
            .map(|l| (l.line_id, l.xml_line_no))
            .collect();
        let detail = map_write(
            self.repo.apply_xml(id, mapping, &actor.audit_id()).await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), invoice_id = %id, lines = req.lines.len(),
            "đã lấy đơn giá hoá đơn nhà cung cấp theo file XML"
        );
        Ok(detail.into())
    }

    pub async fn submit(
        &self,
        _granted: Granted<VendorInvoicePost>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let user = user_id(actor)?;
        let can_approve = actor.has(codes::VENDOR_INVOICE_APPROVE);
        let detail = map_write(
            self.repo
                .submit(id, user, can_approve, &actor.audit_id())
                .await?,
            Op::Submit,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), invoice_id = %id,
            status = detail.invoice.status.as_str(),
            "đã gửi ghi sổ hoá đơn nhà cung cấp"
        );
        Ok(detail.into())
    }

    pub async fn approve(
        &self,
        _granted: Granted<VendorInvoiceApprove>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo.approve(id, user, &actor.audit_id()).await?,
            Op::Approve,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã duyệt hoá đơn nhà cung cấp");
        Ok(detail.into())
    }

    pub async fn reject(
        &self,
        _granted: Granted<VendorInvoiceApprove>,
        actor: &Actor,
        id: Uuid,
        req: InvoiceReasonRequest,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = reason(&req.reason)?;
        let detail = map_write(
            self.repo
                .reject(id, user, reason, &actor.audit_id())
                .await?,
            Op::Reject,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã trả lại hoá đơn nhà cung cấp");
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<VendorInvoicePost>,
        actor: &Actor,
        id: Uuid,
        req: InvoiceReasonRequest,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = reason(&req.reason)?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã huỷ hoá đơn nhà cung cấp");
        Ok(detail.into())
    }

    pub async fn upload_file(
        &self,
        _granted: Granted<VendorInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        kind: InvoiceFileKind,
        original_name: Option<String>,
        bytes: Vec<u8>,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let user = user_id(actor)?;
        let (extension, mime_type, bytes, folder, fallback) = match kind {
            InvoiceFileKind::Document => {
                if bytes.len() > MAX_COA_BYTES {
                    return Err(AppError::Validation(INVOICE_FILE_TOO_LARGE.into()));
                }
                let (k, bytes) = tokio::task::spawn_blocking(move || coa::process(bytes))
                    .await
                    .map_err(|e| AppError::Internal(format!("tác vụ xử lý file hoá đơn lỗi: {e}")))?
                    .map_err(file_error)?;
                (k.extension(), k.mime_type(), bytes, "file", "hoa-don")
            }
            InvoiceFileKind::Xml => (
                XML_EXTENSION,
                XML_MIME_TYPE,
                xml::check(bytes).map_err(xml_error)?,
                "xml",
                "hoa-don-xml",
            ),
        };
        let xml = match kind {
            InvoiceFileKind::Document => None,
            InvoiceFileKind::Xml => einvoice::parse(&bytes),
        };
        let file_id = Uuid::now_v7();
        let destination = format!("vendor-invoices/{id}/{folder}");
        let file_name = format!("{file_id}.{extension}");
        let key = format!("{destination}/{file_name}");
        let file = NewCoaFile {
            file_id,
            destination,
            file_name,
            original_name: document_file_name(&clean_file_name(original_name, fallback), extension),
            mime_type,
            size: bytes.len() as i64,
        };
        if let Err(e) = self.storage.put_private(&key, bytes, mime_type).await {
            tracing::error!(invoice_id = %id, "upload file hoá đơn NCC lên storage lỗi: {e}");
            self.discard(&key).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }
        match self.repo.attach_file(id, kind, file, xml, user).await {
            Ok(written) => match map_write(written, Op::File) {
                Ok(detail) => {
                    tracing::info!(%user, invoice_id = %id, %file_id, "đã gắn file hoá đơn NCC");
                    Ok(detail.into())
                }
                Err(e) => {
                    self.discard(&key).await;
                    Err(e)
                }
            },
            Err(e) => {
                self.discard(&key).await;
                Err(e.into())
            }
        }
    }

    pub async fn remove_file(
        &self,
        _granted: Granted<VendorInvoiceUpdate>,
        actor: &Actor,
        id: Uuid,
        kind: InvoiceFileKind,
    ) -> Result<VendorInvoiceDetailResponse, AppError> {
        let detail = match self.repo.remove_file(id, kind, &actor.audit_id()).await? {
            InvoiceWrite::NoFile if kind == InvoiceFileKind::Xml => {
                return Err(AppError::NotFound(NO_XML_FILE.into()));
            }
            other => map_write(other, Op::File)?,
        };
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "đã gỡ file hoá đơn NCC");
        Ok(detail.into())
    }

    pub async fn download_file(
        &self,
        _granted: Granted<VendorInvoiceView>,
        actor: &Actor,
        id: Uuid,
        kind: InvoiceFileKind,
    ) -> Result<DocumentDownloadResponse, AppError> {
        let invoice = self
            .repo
            .find(id)
            .await?
            .ok_or_else(|| AppError::NotFound(INVOICE_NOT_FOUND.into()))?
            .invoice;
        let file = match kind {
            InvoiceFileKind::Document => invoice
                .file
                .ok_or_else(|| AppError::NotFound(NO_INVOICE_FILE.into()))?,
            InvoiceFileKind::Xml => invoice
                .xml_file
                .ok_or_else(|| AppError::NotFound(NO_XML_FILE.into()))?,
        };
        let url = self
            .storage
            .presign_private_get(
                &file.key,
                DOWNLOAD_TTL,
                &file.mime_type,
                &content_disposition(kind == InvoiceFileKind::Document, &file.original_name),
            )
            .await
            .map_err(|e| AppError::Internal(format!("ký URL tải file hoá đơn NCC: {e}")))?;
        tracing::info!(actor = %actor.audit_id(), invoice_id = %id, "cấp URL tải file hoá đơn NCC");
        Ok(url.into())
    }

    async fn discard(&self, key: &str) {
        if let Err(e) = self.storage.delete_private(&[key.to_owned()]).await {
            tracing::warn!(%key, "không xoá được file hoá đơn NCC mồ côi: {e}");
        }
    }
}

fn file_error(e: CoaError) -> AppError {
    match e {
        CoaError::Unsupported => AppError::Validation(INVOICE_FILE_UNSUPPORTED.into()),
        CoaError::Image(crate::media::upload_image::UploadImageError::Encode(m)) => {
            AppError::Internal(format!("mã hoá ảnh hoá đơn: {m}"))
        }
        CoaError::Image(other) => AppError::Validation(other.to_string()),
    }
}

fn xml_error(e: XmlError) -> AppError {
    AppError::Validation(e.to_string())
}

pub struct LotCostService<R: LotCostRepo> {
    repo: R,
}

impl<R: LotCostRepo> LotCostService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockView>,
        query: CostAdjustmentListQuery,
    ) -> Result<Page<CostAdjustmentResponse>, AppError> {
        check_date_range(query.date_from, query.date_to)?;
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<StockView>,
        id: Uuid,
    ) -> Result<CostAdjustmentDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(COST_ADJUSTMENT_NOT_FOUND.into()))
    }
}

pub(crate) fn receipt_invoiced_error(invoices: &[String]) -> AppError {
    AppError::Conflict(format!(
        "Phiếu nhập đã được lập hoá đơn ({}); huỷ hoá đơn trước rồi mới huỷ phiếu nhập",
        invoices.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use std::{sync::Mutex, time::Duration as StdDuration};

    use chrono::Utc;
    use domain::{
        entities::{
            einvoice::EInvoice,
            item::{ItemRef, ItemType},
            stock::StockDocStatus,
            vendor_invoice::{
                InvoiceGrLineRef, MatchLine, UninvoicedLine, VendorInvoiceDetail,
                VendorInvoiceRecord,
            },
        },
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            vendor_invoice::{UninvoicedFilter, VendorInvoiceFilter},
        },
        storage::{PresignedUrl, StorageError},
    };
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct FakeInvoices {
        created: Mutex<Vec<NewVendorInvoice>>,
        patches: Mutex<Vec<VendorInvoicePatch>>,
        lines: Mutex<Vec<NewInvoiceLine>>,
        line_patches: Mutex<Vec<InvoiceLinePatch>>,
        submits: Mutex<Vec<(Uuid, bool)>>,
        reasons: Mutex<Vec<String>>,
        attached: Mutex<Vec<(InvoiceFileKind, NewCoaFile)>>,
        read: Mutex<Vec<Option<EInvoice>>>,
        mappings: Mutex<Vec<Vec<(Uuid, i32)>>>,
        result: Option<InvoiceWrite<()>>,
    }

    impl FakeInvoices {
        fn answer<T>(&self) -> InvoiceWrite<T> {
            match self.result.clone().unwrap_or(InvoiceWrite::NotFound) {
                InvoiceWrite::Done(()) => panic!("fake không dựng chi tiết hoá đơn"),
                InvoiceWrite::NotFound => InvoiceWrite::NotFound,
                InvoiceWrite::LineNotFound => InvoiceWrite::LineNotFound,
                InvoiceWrite::LinesChanged => InvoiceWrite::LinesChanged,
                InvoiceWrite::WrongStatus(s) => InvoiceWrite::WrongStatus(s),
                InvoiceWrite::VendorNotFound => InvoiceWrite::VendorNotFound,
                InvoiceWrite::VendorInactive => InvoiceWrite::VendorInactive,
                InvoiceWrite::LinesRejected(r) => InvoiceWrite::LinesRejected(r),
                InvoiceWrite::GrNotFound => InvoiceWrite::GrNotFound,
                InvoiceWrite::NothingToInvoice => InvoiceWrite::NothingToInvoice,
                InvoiceWrite::MixedCurrencies => InvoiceWrite::MixedCurrencies,
                InvoiceWrite::ExchangeRateRequired => InvoiceWrite::ExchangeRateRequired,
                InvoiceWrite::CurrencyLocked => InvoiceWrite::CurrencyLocked,
                InvoiceWrite::NoGoodsLines => InvoiceWrite::NoGoodsLines,
                InvoiceWrite::MatchBlocked(m) => InvoiceWrite::MatchBlocked(m),
                InvoiceWrite::SelfApproval => InvoiceWrite::SelfApproval,
                InvoiceWrite::NoFile => InvoiceWrite::NoFile,
                InvoiceWrite::XmlMismatch(i) => InvoiceWrite::XmlMismatch(i),
                InvoiceWrite::XmlNotRead => InvoiceWrite::XmlNotRead,
                InvoiceWrite::XmlLinesUnusable(l) => InvoiceWrite::XmlLinesUnusable(l),
                InvoiceWrite::HasPayments(p) => InvoiceWrite::HasPayments(p),
            }
        }
    }

    impl VendorInvoiceRepo for FakeInvoices {
        async fn list(
            &self,
            _: &VendorInvoiceFilter,
            _: PageRequest,
        ) -> Result<Paged<VendorInvoiceRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<VendorInvoiceDetail>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            invoice: NewVendorInvoice,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.created.lock().unwrap().push(invoice);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            patch: VendorInvoicePatch,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<InvoiceWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            line: NewInvoiceLine,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.lines.lock().unwrap().push(line);
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            patch: InvoiceLinePatch,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.line_patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<InvoiceWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn reorder_lines(
            &self,
            _: Uuid,
            _: Vec<Uuid>,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn apply_xml(
            &self,
            _: Uuid,
            mapping: Vec<(Uuid, i32)>,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.mappings.lock().unwrap().push(mapping);
            Ok(self.answer())
        }
        async fn match_lines(&self, _: Uuid) -> Result<Option<InvoiceMatch>, RepoError> {
            Ok(None)
        }
        async fn submit(
            &self,
            _: Uuid,
            user_id: Uuid,
            can_approve: bool,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.submits.lock().unwrap().push((user_id, can_approve));
            Ok(self.answer())
        }
        async fn approve(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn reject(
            &self,
            _: Uuid,
            _: Uuid,
            reason: String,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            reason: String,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
        async fn attach_file(
            &self,
            _: Uuid,
            kind: InvoiceFileKind,
            file: NewCoaFile,
            xml: Option<EInvoice>,
            _: Uuid,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            self.attached.lock().unwrap().push((kind, file));
            self.read.lock().unwrap().push(xml);
            Ok(self.answer())
        }
        async fn remove_file(
            &self,
            _: Uuid,
            _: InvoiceFileKind,
            _: &str,
        ) -> Result<InvoiceWrite<VendorInvoiceDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn uninvoiced(
            &self,
            _: &UninvoicedFilter,
            _: PageRequest,
        ) -> Result<Paged<UninvoicedLine>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
    }

    #[derive(Default)]
    struct FakeStorage {
        put: Mutex<Vec<String>>,
        deleted: Mutex<Vec<String>>,
    }

    impl ObjectStorage for FakeStorage {
        async fn put_public(
            &self,
            _: &str,
            _: Vec<u8>,
            _: &'static str,
            _: &'static str,
        ) -> Result<(), StorageError> {
            unreachable!("hoá đơn chỉ vào bucket private")
        }
        async fn delete_public(&self, _: &[String]) -> Result<(), StorageError> {
            unreachable!()
        }
        async fn put_private(
            &self,
            key: &str,
            _: Vec<u8>,
            _: &'static str,
        ) -> Result<(), StorageError> {
            self.put.lock().unwrap().push(key.to_owned());
            Ok(())
        }
        async fn get_private(&self, _: &str) -> Result<Vec<u8>, StorageError> {
            unreachable!()
        }
        async fn delete_private(&self, keys: &[String]) -> Result<(), StorageError> {
            self.deleted.lock().unwrap().extend(keys.iter().cloned());
            Ok(())
        }
        async fn presign_private_get(
            &self,
            key: &str,
            _: StdDuration,
            _: &str,
            _: &str,
        ) -> Result<PresignedUrl, StorageError> {
            Ok(PresignedUrl {
                url: format!("https://r2.test/{key}"),
                expires_at: Utc::now(),
            })
        }
    }

    fn service(
        result: Option<InvoiceWrite<()>>,
    ) -> VendorInvoiceService<FakeInvoices, FakeStorage> {
        VendorInvoiceService::new(
            FakeInvoices {
                result,
                ..Default::default()
            },
            FakeStorage::default(),
        )
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn create_req(extra: serde_json::Value) -> CreateVendorInvoiceRequest {
        let mut base = json!({
            "vendor_id": Uuid::now_v7(), "number": "0001234", "invoice_date": today_vn()
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    fn line_req(body: serde_json::Value) -> InvoiceLineRequest {
        serde_json::from_value(body).unwrap()
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần 422, nhận {other:?}"),
        }
    }

    fn conflict(err: AppError) -> String {
        match err {
            AppError::Conflict(m) => m,
            other => panic!("cần 409, nhận {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancel_names_the_payments_in_the_way() {
        let err = service(Some(InvoiceWrite::HasPayments(vec![
            "VP2612-0001".into(),
            "VP2612-0002".into(),
        ])))
        .cancel(
            grant(),
            &user(),
            Uuid::now_v7(),
            InvoiceReasonRequest {
                reason: "sai hoá đơn".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(conflict(err).contains("VP2612-0001, VP2612-0002"));
    }

    #[tokio::test]
    async fn create_normalizes_header_and_lines() {
        let svc = service(None);
        let actor = user();
        let gr_line = Uuid::now_v7();
        let err = svc
            .create(
                grant(),
                &actor,
                create_req(json!({
                    "series": " 1C26TAA ", "number": " 0001234 ", "notes": "  ",
                    "lines": [
                        {"gr_line_id": gr_line, "qty": "10.500"},
                        {"line_type": "FREIGHT", "description": "  Cước xe  ", "qty": "1",
                         "unit_price": "500000", "vat_rate_pct": "8"}
                    ]
                })),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == INVOICE_NOT_FOUND));
        let created = svc.repo.created.lock().unwrap();
        let inv = &created[0];
        assert_eq!(inv.series.as_deref(), Some("1C26TAA"));
        assert_eq!(inv.number, "0001234");
        assert_eq!(inv.notes, None);
        assert_eq!(inv.currency, Some(Currency::Vnd));
        assert_eq!(Some(inv.created_by), actor.user_id());
        assert_eq!(inv.lines[0].target, InvoiceLineTarget::GrLine(gr_line));
        assert_eq!(inv.lines[0].qty.to_string(), "10.5");
        assert_eq!(inv.lines[0].unit_price, None);
        assert_eq!(
            inv.lines[1].target,
            InvoiceLineTarget::Charge {
                line_type: InvoiceLineType::Freight,
                description: "Cước xe".into()
            }
        );
    }

    #[tokio::test]
    async fn create_prefill_leaves_currency_to_the_receipts() {
        let svc = service(None);
        let gr = Uuid::now_v7();
        svc.create(
            grant(),
            &user(),
            create_req(json!({"series": "", "gr_ids": [gr]})),
        )
        .await
        .unwrap_err();
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(created[0].currency, None);
        assert_eq!(created[0].series, None);
        assert_eq!(created[0].prefill_gr_ids, vec![gr]);
    }

    #[tokio::test]
    async fn create_rejects_inconsistent_requests() {
        let svc = service(None);
        let actor = user();
        let today = today_vn();
        let goods = json!({"gr_line_id": Uuid::now_v7(), "qty": "1"});
        for (extra, message) in [
            (
                json!({"gr_ids": [Uuid::now_v7()], "lines": [goods.clone()]}),
                PREFILL_WITH_LINES,
            ),
            (
                json!({"gr_ids": (0..51).map(|_| Uuid::now_v7()).collect::<Vec<_>>()}),
                TOO_MANY_RECEIPTS,
            ),
            (
                json!({"invoice_date": today.succ_opt().unwrap()}),
                INVOICE_DATE_IN_FUTURE,
            ),
            (
                json!({"due_date": today.pred_opt().unwrap()}),
                DUE_BEFORE_INVOICE,
            ),
            (json!({"currency": "USD"}), USD_RATE_REQUIRED),
            (
                json!({"currency": "VND", "exchange_rate": "25000"}),
                VND_RATE_MUST_BE_ONE,
            ),
            (json!({"number": "   "}), NUMBER_REQUIRED),
            (json!({"series": "X".repeat(21)}), SERIES_TOO_LONG),
            (
                json!({"lines": [{"gr_line_id": Uuid::now_v7(), "description": "x", "qty": "1"}]}),
                LINE_TARGET_INVALID,
            ),
            (
                json!({"lines": [{"line_type": "OTHER", "description": " ", "qty": "1",
                                  "unit_price": "1"}]}),
                DESCRIPTION_REQUIRED,
            ),
            (
                json!({"lines": [{"line_type": "FREIGHT", "description": "Cước", "qty": "1"}]}),
                CHARGE_PRICE_REQUIRED,
            ),
            (
                json!({"lines": [{"line_type": "GOODS", "qty": "1"}]}),
                LINE_TARGET_INVALID,
            ),
            (
                json!({"lines": [{"gr_line_id": Uuid::now_v7(), "line_type": "FREIGHT",
                                  "description": "Cước", "qty": "1", "unit_price": "1"}]}),
                LINE_TARGET_INVALID,
            ),
            (
                json!({"lines": [{"gr_line_id": Uuid::now_v7(), "qty": "-1"}]}),
                INVALID_QTY,
            ),
        ] {
            let err = svc
                .create(grant(), &actor, create_req(extra.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{extra}");
        }
        assert!(svc.repo.created.lock().unwrap().is_empty());

        let err = svc
            .create(grant(), &Actor::System, create_req(json!({})))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(m) if m == USER_REQUIRED));
    }

    #[tokio::test]
    async fn update_and_line_patches_are_validated_before_the_repo() {
        let svc = service(None);
        let actor = user();
        let id = Uuid::now_v7();
        let empty: UpdateVendorInvoiceRequest = serde_json::from_value(json!({})).unwrap();
        assert_eq!(
            validation(svc.update(grant(), &actor, id, empty).await.unwrap_err()),
            NOTHING_TO_UPDATE
        );
        let clear: UpdateVendorInvoiceRequest =
            serde_json::from_value(json!({"due_date": null, "notes": " "})).unwrap();
        svc.update(grant(), &actor, id, clear).await.unwrap_err();
        let patch = svc.repo.patches.lock().unwrap().pop().unwrap();
        assert_eq!(patch.due_date, Some(None));
        assert_eq!(patch.notes, Some(None));
        assert!(!patch.touches_draft_only_fields());

        let blank: UpdateInvoiceLineRequest =
            serde_json::from_value(json!({"description": "  "})).unwrap();
        assert_eq!(
            validation(
                svc.update_line(grant(), &actor, id, Uuid::now_v7(), blank)
                    .await
                    .unwrap_err()
            ),
            DESCRIPTION_REQUIRED
        );
        let ok: UpdateInvoiceLineRequest =
            serde_json::from_value(json!({"unit_price": "26000.50"})).unwrap();
        svc.update_line(grant(), &actor, id, Uuid::now_v7(), ok)
            .await
            .unwrap_err();
        let lp = svc.repo.line_patches.lock().unwrap().pop().unwrap();
        assert_eq!(lp.unit_price.unwrap().to_string(), "26000.5");
    }

    #[tokio::test]
    async fn submit_passes_approval_right_and_reasons_are_required() {
        let svc = service(None);
        let id = Uuid::now_v7();
        let clerk = user();
        let chief = Actor::user(Uuid::now_v7(), [codes::VENDOR_INVOICE_APPROVE.to_owned()]);
        svc.submit(grant(), &clerk, id).await.unwrap_err();
        svc.submit(grant(), &chief, id).await.unwrap_err();
        assert_eq!(
            *svc.repo.submits.lock().unwrap(),
            vec![
                (clerk.user_id().unwrap(), false),
                (chief.user_id().unwrap(), true)
            ]
        );

        let blank = || InvoiceReasonRequest {
            reason: "  ".into(),
        };
        for err in [
            svc.reject(grant(), &chief, id, blank()).await.unwrap_err(),
            svc.cancel(grant(), &chief, id, blank()).await.unwrap_err(),
        ] {
            assert_eq!(validation(err), REASON_REQUIRED);
        }
        svc.cancel(
            grant(),
            &chief,
            id,
            InvoiceReasonRequest {
                reason: " NCC xuất sai giá ".into(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(*svc.repo.reasons.lock().unwrap(), vec!["NCC xuất sai giá"]);
    }

    fn match_line(line_no: i32, issues: Vec<MatchIssue>) -> MatchLine {
        MatchLine {
            line_id: Uuid::now_v7(),
            line_no,
            item: ItemRef {
                id: Uuid::now_v7(),
                code: "GLY".into(),
                name: "Glycerin".into(),
                item_type: ItemType::RawMaterial,
                base_uom_code: "kg".into(),
                is_active: true,
            },
            uom_code: "kg".into(),
            po_line: None,
            gr_line: InvoiceGrLineRef {
                id: Uuid::now_v7(),
                gr_id: Uuid::now_v7(),
                gr_number: "GR2612-0001".into(),
                gr_status: StockDocStatus::Posted,
                line_no: 1,
                received_qty: Decimal::from(100),
                unit_cost: Decimal::from(25_000),
                lot_id: None,
                lot_code: None,
                po_number: None,
                po_unit_price: None,
            },
            gr_currency: Currency::Vnd,
            invoiced_elsewhere_qty: Decimal::ZERO,
            qty: Decimal::from(100),
            unit_price: Decimal::from(25_000),
            price_diff_pct: None,
            po_price_diff_pct: None,
            issues,
        }
    }

    #[tokio::test]
    async fn results_map_to_vietnamese_messages_and_http_codes() {
        let id = Uuid::now_v7();
        let actor = user();
        let blocked = InvoiceMatch {
            lines: vec![
                match_line(
                    1,
                    vec![
                        MatchIssue::OverInvoiced {
                            remaining: Decimal::from(20),
                        },
                        MatchIssue::QtyOverOrdered {
                            ordered_qty_base: Decimal::from(100),
                            invoiced_qty_base: Decimal::from(140),
                        },
                    ],
                ),
                match_line(2, vec![MatchIssue::NotFromPo]),
                match_line(
                    3,
                    vec![MatchIssue::PriceVariance {
                        gr_price: Decimal::from(25_000),
                        invoice_price: Decimal::from(26_000),
                        diff_pct: Some(Decimal::from(4)),
                    }],
                ),
            ],
        };
        let svc = service(Some(InvoiceWrite::MatchBlocked(Box::new(blocked))));
        let message = conflict(svc.submit(grant(), &actor, id).await.unwrap_err());
        assert_eq!(
            message,
            "Chưa gửi ghi sổ được (xem GET /vendor-invoices/{id}/match): Dòng 1: vượt lượng \
             nhận của GR2612-0001 (còn lập hoá đơn được 20); Dòng 2: phiếu nhập GR2612-0001 \
             không theo phiếu mua hàng"
        );

        let svc = service(Some(InvoiceWrite::LinesRejected(vec![
            (
                0,
                InvoiceLineRejection::NotFromPo {
                    gr_number: "GR2612-0002".into(),
                },
            ),
            (
                2,
                InvoiceLineRejection::OverInvoiced {
                    gr_number: "GR2612-0001".into(),
                    line_no: 3,
                    remaining: Decimal::from(5),
                    uom_code: "kg".into(),
                },
            ),
        ])));
        let err = svc
            .add_line(
                grant(),
                &actor,
                id,
                line_req(json!({"gr_line_id": Uuid::now_v7(), "qty": "1"})),
            )
            .await
            .unwrap_err();
        assert_eq!(
            validation(err),
            "phiếu nhập GR2612-0002 mua trực tiếp (không theo phiếu mua hàng): hoá đơn ghi trên \
             phiếu nhập; Dòng 2: vượt lượng nhận của GR2612-0001 dòng 3 (còn lập hoá đơn được \
             5 kg)"
        );

        let svc = service(Some(InvoiceWrite::SelfApproval));
        assert!(matches!(
            svc.approve(grant(), &actor, id).await.unwrap_err(),
            AppError::Forbidden(m) if m == SELF_APPROVAL
        ));

        let svc = service(Some(InvoiceWrite::WrongStatus(InvoiceStatus::Posted)));
        assert_eq!(
            conflict(svc.delete(grant(), &actor, id).await.unwrap_err()),
            "Chỉ xoá được hoá đơn nháp (hoá đơn đang ở trạng thái đã ghi sổ); hoá đơn đã ghi sổ \
             hãy huỷ"
        );
        let posted_patch: UpdateVendorInvoiceRequest =
            serde_json::from_value(json!({"number": "99"})).unwrap();
        assert_eq!(
            conflict(
                svc.update(grant(), &actor, id, posted_patch)
                    .await
                    .unwrap_err()
            ),
            POSTED_EDITABLE_FIELDS
        );
        let svc = service(Some(InvoiceWrite::WrongStatus(InvoiceStatus::Draft)));
        assert_eq!(
            conflict(
                svc.cancel(
                    grant(),
                    &actor,
                    id,
                    InvoiceReasonRequest { reason: "x".into() }
                )
                .await
                .unwrap_err()
            ),
            "Chỉ huỷ được hoá đơn đã ghi sổ (hoá đơn đang ở trạng thái nháp); hoá đơn nháp hãy xoá"
        );

        for (result, expected) in [
            (InvoiceWrite::NoGoodsLines, NO_GOODS_LINES),
            (InvoiceWrite::MixedCurrencies, MIXED_CURRENCIES),
            (InvoiceWrite::GrNotFound, PREFILL_GR_NOT_FOUND),
        ] {
            let svc = service(Some(result));
            assert_eq!(
                validation(svc.submit(grant(), &actor, id).await.unwrap_err()),
                expected
            );
        }
        let svc = service(Some(InvoiceWrite::NoFile));
        for (kind, expected) in [
            (InvoiceFileKind::Document, NO_INVOICE_FILE),
            (InvoiceFileKind::Xml, NO_XML_FILE),
        ] {
            assert!(matches!(
                svc.remove_file(grant(), &actor, id, kind).await.unwrap_err(),
                AppError::NotFound(m) if m == expected
            ));
        }
    }

    #[tokio::test]
    async fn apply_xml_sends_each_line_once_and_explains_refusals() {
        let actor = user();
        let id = Uuid::now_v7();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let req = |lines: &[(Uuid, i32)]| -> ApplyXmlRequest {
            serde_json::from_value(json!({
                "lines": lines
                    .iter()
                    .map(|(line_id, no)| json!({ "line_id": line_id, "xml_line_no": no }))
                    .collect::<Vec<_>>()
            }))
            .unwrap()
        };
        let svc = service(Some(InvoiceWrite::XmlNotRead));
        let err = svc
            .apply_xml(grant(), &actor, id, req(&[(a, 1), (a, 2)]))
            .await
            .unwrap_err();
        assert_eq!(validation(err), XML_LINE_REPEATED);
        assert!(svc.repo.mappings.lock().unwrap().is_empty());
        let err = svc
            .apply_xml(grant(), &actor, id, req(&[(a, 1), (b, 1)]))
            .await
            .unwrap_err();
        assert_eq!(conflict(err), XML_NOT_READ);
        assert_eq!(*svc.repo.mappings.lock().unwrap(), [vec![(a, 1), (b, 1)]]);

        let svc = service(Some(InvoiceWrite::XmlLinesUnusable(vec![1, 3])));
        let err = svc
            .apply_xml(grant(), &actor, id, req(&[(a, 9)]))
            .await
            .unwrap_err();
        assert!(validation(err).ends_with("dòng 1, 3"));

        let svc = service(Some(InvoiceWrite::XmlMismatch(XmlIssue::Total {
            invoice: Decimal::new(37152, 2),
            xml: Decimal::new(9_288_000_000, 2),
        })));
        let message = conflict(svc.submit(grant(), &actor, id).await.unwrap_err());
        assert!(message.contains("(371.52)") && message.contains("(92880000)"));
    }

    #[tokio::test]
    async fn xml_upload_is_checked_stored_privately_and_discarded_on_failure() {
        let svc = service(None);
        let actor = user();
        let id = Uuid::now_v7();
        let err = svc
            .upload_file(
                grant(),
                &actor,
                id,
                InvoiceFileKind::Xml,
                Some("x.xml".into()),
                b"<?xml version=\"1.0\"?><!DOCTYPE x [<!ENTITY a \"b\">]><x/>".to_vec(),
            )
            .await
            .unwrap_err();
        validation(err);
        assert!(svc.storage.put.lock().unwrap().is_empty());

        let err = svc
            .upload_file(
                grant(),
                &actor,
                id,
                InvoiceFileKind::Xml,
                Some("HD 0001234.XML".into()),
                b"\xEF\xBB\xBF<?xml version=\"1.0\"?><HDon/>".to_vec(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == INVOICE_NOT_FOUND));
        let put = svc.storage.put.lock().unwrap().clone();
        assert_eq!(put.len(), 1);
        assert!(put[0].starts_with(&format!("vendor-invoices/{id}/xml/")));
        assert!(put[0].ends_with(".xml"));
        assert_eq!(*svc.storage.deleted.lock().unwrap(), put);
        {
            let attached = svc.repo.attached.lock().unwrap();
            let (kind, file) = &attached[0];
            assert_eq!(*kind, InvoiceFileKind::Xml);
            assert_eq!(file.mime_type, XML_MIME_TYPE);
            assert_eq!(file.original_name, "HD 0001234.xml");
            assert_eq!(*svc.repo.read.lock().unwrap(), [None]);
        }

        svc.upload_file(
            grant(),
            &actor,
            id,
            InvoiceFileKind::Xml,
            None,
            "<HDon><DLHDon><TTChung><SHDon>4321</SHDon></TTChung><NDHDon><TToan>\
             <TgTTTBSo>1080</TgTTTBSo></TToan></NDHDon></DLHDon></HDon>"
                .into(),
        )
        .await
        .unwrap_err();
        assert_eq!(
            svc.repo.read.lock().unwrap()[1].as_ref().unwrap().number,
            "4321"
        );

        let err = svc
            .upload_file(
                grant(),
                &actor,
                id,
                InvoiceFileKind::Document,
                None,
                b"not a pdf".to_vec(),
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), INVOICE_FILE_UNSUPPORTED);
    }

    #[test]
    fn receipt_cancel_message_lists_invoices() {
        assert_eq!(
            conflict(receipt_invoiced_error(&[
                "VI2612-0001".into(),
                "VI2612-0003".into()
            ])),
            "Phiếu nhập đã được lập hoá đơn (VI2612-0001, VI2612-0003); huỷ hoá đơn trước rồi \
             mới huỷ phiếu nhập"
        );
    }
}
