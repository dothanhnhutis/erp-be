use chrono::{DateTime, Duration, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        goods_receipt::{GrSourceType, ReceiptCheck},
        package::MAX_PACKAGES_PER_LINE,
        stock::StockDocStatus,
    },
    permissions::{
        GoodsReceiptCreate, GoodsReceiptDelete, GoodsReceiptPost, GoodsReceiptUpdate,
        GoodsReceiptView,
    },
    repositories::{
        goods_receipt::{
            GoodsReceiptPatch, GoodsReceiptRepo, GrLinePatch, GrLineRejection, GrLineTarget,
            GrWrite, NewGoodsReceipt, NewGrLine, NewReceiptVendorLot, PoPrefill, PoRejection,
            VendorLotInput,
        },
        stock::NewCoaFile,
    },
    storage::ObjectStorage,
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{
    CANCEL_REASON_REQUIRED, bins_counting_error, doc_status_label, shortfall_error, today_vn,
    vendor_lot::{EXPIRY_NOT_AFTER_MFG, VENDOR_LOT_CODE_REQUIRED},
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        goods_receipt::{
            CreateGoodsReceiptRequest, GoodsReceiptDetailResponse, GoodsReceiptListQuery,
            GoodsReceiptResponse, GrLineRequest, MAX_PREFILL_ORDERS, NewVendorLotRequest,
            ReceiptCheckRequest, UpdateGoodsReceiptRequest, UpdateGrLineRequest,
        },
        item_file::DocumentDownloadResponse,
        line_order::ReorderLinesRequest,
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        stock::{CancelStockDocRequest, VENDOR_LOT_CODE_MAX_CHARS},
    },
    errors::{AppError, LINES_CHANGED, VND_RATE_MUST_BE_ONE},
    media::{
        clean_file_name,
        coa::{self, CoaError, MAX_COA_BYTES},
        content_disposition, document_file_name,
    },
    services::{
        catalog::item_file::DOWNLOAD_TTL,
        master_data::{
            DecimalLimit, check_decimal, normalize_name, normalize_optional_text, ten_pow,
        },
        purchasing::{
            purchase_order::{
                INVALID_EXCHANGE_RATE, INVALID_QTY, INVALID_UNIT_PRICE, MONEY_LIMIT, PRICE_LIMIT,
                RATE_LIMIT, TOO_MANY_LINES, USD_RATE_REQUIRED, VENDOR_INACTIVE, VENDOR_NOT_FOUND,
                status_label,
            },
            vendor_invoice::receipt_invoiced_error,
        },
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const GR_NOT_FOUND: &str = "Không tìm thấy phiếu nhập kho";
pub const GR_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong phiếu nhập kho";
pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới lập, ghi sổ hoặc huỷ phiếu nhập kho";
pub const PO_VENDOR_REQUIRED: &str = "Phiếu nhập theo phiếu mua hàng phải có nhà cung cấp";
pub const SELLER_REQUIRED: &str =
    "Mua trực tiếp không có nhà cung cấp trong danh mục: vui lòng nhập tên người bán";
pub const PREFILL_ONLY_FOR_PO: &str = "Chỉ phiếu nhập theo phiếu mua hàng mới điền sẵn từ PO";
pub const PREFILL_WITH_LINES: &str =
    "Điền sẵn từ PO thì không gửi kèm dòng; thêm / sửa dòng sau khi tạo phiếu";
pub const PREFILL_LOCATION_REQUIRED: &str = "Vui lòng chọn kho nhận để điền sẵn dòng từ PO";
pub const RECEIVING_BINS_WITHOUT_PREFILL: &str =
    "Vị trí nhận mặc định chỉ dùng khi điền sẵn dòng từ phiếu mua hàng";
pub const TOO_MANY_RECEIVING_BINS: &str = "Tối đa 5 vị trí nhận mặc định (một vị trí mỗi loại khu)";
pub const CHECK_MISMATCH_INCOMPLETE: &str =
    "Hàng không khớp: vui lòng chọn cách đối chiếu và ghi rõ chỗ không khớp";
pub const RECEIVING_BIN_INVALID: &str = "Vị trí nhận mặc định phải là vị trí nhận hàng đang dùng \
                                         của kho nhận, mỗi loại khu một vị trí";
const MAX_RECEIVING_BINS: usize = 5;
pub const TOO_MANY_ORDERS: &str = "Tối đa 50 phiếu mua hàng mỗi lần điền sẵn";
pub const LINE_TARGET_INVALID: &str = "Dòng theo phiếu mua hàng chỉ gửi po_line_id; dòng mua trực \
     tiếp gửi item_id và uom_id";
pub const UNIT_COST_REQUIRED: &str =
    "Dòng mua trực tiếp cần đơn giá (nhập 0 nếu là hàng tặng / mẫu)";
pub const VENDOR_LOT_BOTH: &str = "Chọn lô NCC có sẵn (vendor_lot_id) hoặc khai báo lô NCC mới \
     (new_vendor_lot), không gửi cả hai";
pub const INVALID_PACKAGE_COUNT: &str = "Số thùng phải từ 1 đến 1000";
pub(crate) const PACKAGE_SPLIT_FAILED: &str =
    "lượng quá nhỏ để chia thành ngần ấy thùng (mỗi thùng phải từ 0,000001 đơn vị chính)";
pub const INVALID_EXTRA_COST: &str =
    "Chi phí mua phải từ 0 trở lên, tối đa 13 chữ số phần nguyên và 2 chữ số thập phân";
pub const LINE_AMOUNT_TOO_LARGE: &str =
    "Thành tiền của dòng vượt giới hạn (tối đa 13 chữ số phần nguyên)";
pub const RECEIVED_AT_IN_FUTURE: &str = "Thời điểm nhận hàng không được sau hiện tại";
pub const INVOICE_DATE_IN_FUTURE: &str = "Ngày hoá đơn không được sau hôm nay";
pub const NO_LINES: &str = "Phiếu chưa có dòng nào";
pub const ONLY_DRAFT_DELETABLE: &str = "Chỉ xoá được phiếu nháp; phiếu đã ghi sổ hãy huỷ";
pub const ONLY_DRAFT_LINES_EDITABLE: &str = "Chỉ sửa được dòng của phiếu nháp";
pub const POSTED_EDITABLE_FIELDS: &str = "Phiếu đã ghi sổ chỉ sửa được số / ngày hoá đơn, số \
     phiếu giao hàng và ghi chú";
pub const INVOICE_REQUIRED: &str = "Phiếu mua trực tiếp cần số và ngày hoá đơn trước khi ghi sổ";
pub const INVOICE_CHECK_FAILED: &str = "Phiếu mua trực tiếp đã ghi sổ phải có số và ngày hoá \
     đơn; số hoá đơn không được để trống";
pub const CURRENCY_LOCKED: &str = "Chỉ đổi được loại tiền khi phiếu chưa có dòng";
pub const RATE_FROM_ORDERS: &str = "Phiếu nhập theo phiếu mua hàng lấy tỉ giá theo từng phiếu mua, \
     không sửa được";
pub const PREFILL_PO_NOT_FOUND: &str = "Có phiếu mua hàng không tồn tại";
pub const NOTHING_TO_RECEIVE: &str = "Các phiếu mua hàng đã nhận đủ, không còn gì để nhận";
pub const NO_INVOICE_FILE: &str = "Phiếu chưa có file hoá đơn";
pub const INVOICE_FILE_TOO_LARGE: &str = "File hoá đơn tối đa 20 MB";
pub const INVOICE_FILE_UNSUPPORTED: &str = "File hoá đơn chỉ nhận PDF hoặc ảnh JPG, PNG, WebP";
const STORAGE_FAILED: &str = "Không lưu được file, vui lòng thử lại sau";

const CLOCK_SKEW_MINUTES: i64 = 5;

const QTY_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 3,
    int_digits: 12,
    allow_zero: false,
};
const LINE_AMOUNT_INT_DIGITS: u32 = 13;

#[derive(Debug, Clone, Copy)]
enum Op {
    Update,
    Delete,
    EditLines,
    Post,
    Cancel,
    InvoiceFile,
}

fn wrong_status(op: Op, status: StockDocStatus) -> AppError {
    let label = doc_status_label(status);
    AppError::Conflict(match op {
        Op::Update if status == StockDocStatus::Posted => POSTED_EDITABLE_FIELDS.to_owned(),
        Op::Update => format!("Phiếu {label} không sửa được"),
        Op::Delete => ONLY_DRAFT_DELETABLE.to_owned(),
        Op::EditLines => ONLY_DRAFT_LINES_EDITABLE.to_owned(),
        Op::Post => format!("Chỉ ghi sổ được phiếu nháp (phiếu đang ở trạng thái {label})"),
        Op::Cancel => format!(
            "Chỉ huỷ được phiếu đã ghi sổ (phiếu đang ở trạng thái {label}); phiếu nháp hãy xoá"
        ),
        Op::InvoiceFile => format!("Phiếu {label} không gắn / gỡ được file hoá đơn"),
    })
}

fn po_reason(po_number: &str, r: PoRejection) -> String {
    match r {
        PoRejection::NotOpen(s) => format!(
            "phiếu mua hàng {po_number} đang ở trạng thái {}, không nhận hàng được",
            status_label(s)
        ),
        PoRejection::OtherVendor => {
            format!("phiếu mua hàng {po_number} của nhà cung cấp khác")
        }
        PoRejection::CurrencyMismatch(c) => format!(
            "phiếu mua hàng {po_number} dùng tiền {}, khác loại tiền của phiếu nhập",
            c.as_str()
        ),
    }
}

fn rejection_reason(r: &GrLineRejection) -> String {
    match r {
        GrLineRejection::PackageCountTooHigh => PACKAGE_SPLIT_FAILED.into(),
        GrLineRejection::ItemNotFound => "hàng hoá không tồn tại".into(),
        GrLineRejection::ItemInactive => "hàng hoá đang tắt".into(),
        GrLineRejection::ItemUntracked => "hàng hoá không quản lý tồn kho".into(),
        GrLineRejection::ItemNotSupplied => {
            "hàng hoá không có trong danh sách hàng của nhà cung cấp".into()
        }
        GrLineRejection::BinNotFound => "vị trí không tồn tại".into(),
        GrLineRejection::BinInactive => "vị trí, khu vực hoặc kho đang tắt".into(),
        GrLineRejection::BinZoneMismatch => {
            "khu vực của vị trí không dành cho loại hàng này".into()
        }
        GrLineRejection::BinTypeMismatch { requires_qc: true } => {
            "hàng phải giữ lại (chờ QC hoặc đối chiếu không khớp) phải nhận vào vị trí tạm trữ"
                .into()
        }
        GrLineRejection::BinTypeMismatch { requires_qc: false } => {
            "hàng dùng được ngay nhận vào vị trí bảo quản hoặc tạm trữ".into()
        }
        GrLineRejection::BinCounting => "vị trí đang kiểm kê".into(),
        GrLineRejection::UomNotUsable => "đơn vị tính không dùng được cho hàng hoá này \
             (chỉ đơn vị chính, đơn vị cùng nhóm hoặc đơn vị đã khai báo quy đổi)"
            .into(),
        GrLineRejection::FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)".into()
        }
        GrLineRejection::UomFixedByPo => {
            "dòng theo phiếu mua hàng nhận theo đơn vị của dòng PO, không đổi được đơn vị".into()
        }
        GrLineRejection::VendorLotNotFound => {
            "lô NCC không tồn tại hoặc thuộc hàng hoá khác".into()
        }
        GrLineRejection::VendorLotOtherVendor => {
            "lô NCC thuộc nhà cung cấp khác nhà cung cấp của phiếu".into()
        }
        GrLineRejection::VendorLotConflict => "số lô NCC đã có với nhà sản xuất / xuất xứ khác \
             (hoặc cùng ngày nhưng khác cách ghi ngày); hãy chọn lô NCC có sẵn, hoặc nhập NSX / \
             HSD nếu đây là lô khác"
            .into(),
        GrLineRejection::VendorLotAmbiguous => "số lô NCC này có nhiều lô khác ngày sản xuất / \
             hạn dùng; hãy nhập NSX / HSD hoặc chọn lô NCC có sẵn"
            .into(),
        GrLineRejection::PoLineNotFound => "dòng phiếu mua hàng không tồn tại".into(),
        GrLineRejection::PoLineRequired => {
            "phiếu nhập theo phiếu mua hàng: dòng phải chọn dòng PO".into()
        }
        GrLineRejection::PoLineNotAllowed => {
            "phiếu mua trực tiếp không nhận dòng của phiếu mua hàng".into()
        }
        GrLineRejection::Po { po_number, reason } => po_reason(po_number, *reason),
        GrLineRejection::OverReceipt {
            po_number,
            po_line_no,
            remaining,
            uom_code,
        } => format!(
            "vượt số đặt của {po_number} dòng {po_line_no} (còn nhận được {remaining} {uom_code})"
        ),
        GrLineRejection::CheckRequired => {
            "chưa chọn cách đối chiếu (nhãn phụ, COA giấy hoặc COA qua mail)".into()
        }
        GrLineRejection::VendorLotRequired => {
            "chưa có số lô NCC; nhập theo nhãn phụ, file COA có thể bổ sung sau".into()
        }
        GrLineRejection::NoReceivingBin => {
            "kho nhận không có vị trí nhận phù hợp đang bật ở khu dành cho loại hàng này \
             (chế độ Cơ bản: vị trí bảo quản; chế độ GMP: vị trí tạm trữ)"
                .into()
        }
    }
}

fn map_write<T>(written: GrWrite<T>, op: Op) -> Result<T, AppError> {
    let joined = |items: Vec<String>| items.join("; ");
    match written {
        GrWrite::Done(value) => Ok(value),
        GrWrite::NotFound => Err(AppError::NotFound(GR_NOT_FOUND.into())),
        GrWrite::LineNotFound => Err(AppError::NotFound(GR_LINE_NOT_FOUND.into())),
        GrWrite::LinesChanged => Err(AppError::Conflict(LINES_CHANGED.into())),
        GrWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        GrWrite::VendorNotFound => Err(AppError::Validation(VENDOR_NOT_FOUND.into())),
        GrWrite::VendorInactive => Err(AppError::Conflict(VENDOR_INACTIVE.into())),
        GrWrite::LinesRejected(rejected) => Err(AppError::Validation(joined(
            rejected
                .iter()
                .map(|(no, r)| format!("Dòng {no}: {}", rejection_reason(r)))
                .collect(),
        ))),
        GrWrite::PrefillRejected(rejected) => Err(AppError::Validation(joined(
            rejected
                .iter()
                .map(|(po, no, r)| format!("{po} dòng {no}: {}", rejection_reason(r)))
                .collect(),
        ))),
        GrWrite::PoNotFound => Err(AppError::Validation(PREFILL_PO_NOT_FOUND.into())),
        GrWrite::OrdersRejected(rejected) => Err(AppError::Validation(joined(
            rejected.iter().map(|(po, r)| po_reason(po, *r)).collect(),
        ))),
        GrWrite::NothingToReceive => Err(AppError::Conflict(NOTHING_TO_RECEIVE.into())),
        GrWrite::ReceivingBinInvalid => Err(AppError::Validation(RECEIVING_BIN_INVALID.into())),
        GrWrite::ExchangeRateRequired => Err(AppError::Validation(USD_RATE_REQUIRED.into())),
        GrWrite::RateFromOrders => Err(AppError::Conflict(RATE_FROM_ORDERS.into())),
        GrWrite::CurrencyLocked => Err(AppError::Conflict(CURRENCY_LOCKED.into())),
        GrWrite::NoLines => Err(AppError::Validation(NO_LINES.into())),
        GrWrite::InvoiceRequired => Err(AppError::Validation(INVOICE_REQUIRED.into())),
        GrWrite::Shortfall(short) => Err(shortfall_error("huỷ phiếu", &short)),
        GrWrite::BinsCounting(bins) => Err(bins_counting_error("huỷ phiếu", bins)),
        GrWrite::NoInvoiceFile => Err(AppError::NotFound(NO_INVOICE_FILE.into())),
        GrWrite::Invoiced(invoices) => Err(receipt_invoiced_error(&invoices)),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn qty(value: Decimal) -> Result<Decimal, AppError> {
    check_decimal(value, QTY_LIMIT, INVALID_QTY)
}

fn unit_cost(value: Decimal) -> Result<Decimal, AppError> {
    check_decimal(value, PRICE_LIMIT, INVALID_UNIT_PRICE)
}

pub(crate) fn package_count(value: i32) -> Result<i32, AppError> {
    if (1..=MAX_PACKAGES_PER_LINE).contains(&value) {
        Ok(value)
    } else {
        Err(AppError::Validation(INVALID_PACKAGE_COUNT.into()))
    }
}

fn check_line_amount(qty: Decimal, cost: Decimal) -> Result<(), AppError> {
    match qty.checked_mul(cost) {
        Some(v) if v.round_dp(2) < ten_pow(LINE_AMOUNT_INT_DIGITS) => Ok(()),
        _ => Err(AppError::Validation(LINE_AMOUNT_TOO_LARGE.into())),
    }
}

fn check_received_at(at: DateTime<Utc>) -> Result<DateTime<Utc>, AppError> {
    if at > Utc::now() + Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err(AppError::Validation(RECEIVED_AT_IN_FUTURE.into()));
    }
    Ok(at)
}

fn check_invoice_date(date: NaiveDate) -> Result<NaiveDate, AppError> {
    if date > today_vn() {
        return Err(AppError::Validation(INVOICE_DATE_IN_FUTURE.into()));
    }
    Ok(date)
}

fn rate(value: Option<Decimal>) -> Result<Option<Decimal>, AppError> {
    value
        .map(|r| check_decimal(r, RATE_LIMIT, INVALID_EXCHANGE_RATE))
        .transpose()
}

fn new_vendor_lot(req: NewVendorLotRequest) -> Result<NewReceiptVendorLot, AppError> {
    if let (Some(mfg), Some(expiry)) = (req.mfg_date, req.expiry_date)
        && expiry.date() <= mfg.date()
    {
        return Err(AppError::Validation(EXPIRY_NOT_AFTER_MFG.into()));
    }
    Ok(NewReceiptVendorLot {
        vendor_lot_code: normalize_name(
            &req.vendor_lot_code,
            VENDOR_LOT_CODE_MAX_CHARS,
            VENDOR_LOT_CODE_REQUIRED,
        )?,
        coa_name: req.coa_name.as_deref().and_then(normalize_optional_text),
        manufacturer: req
            .manufacturer
            .as_deref()
            .and_then(normalize_optional_text),
        origin: req.origin.as_deref().and_then(normalize_optional_text),
        mfg: req.mfg_date,
        expiry: req.expiry_date,
    })
}

fn vendor_lot_input(
    existing: Option<Uuid>,
    new: Option<NewVendorLotRequest>,
) -> Result<Option<VendorLotInput>, AppError> {
    match (existing, new) {
        (Some(_), Some(_)) => Err(AppError::Validation(VENDOR_LOT_BOTH.into())),
        (Some(id), None) => Ok(Some(VendorLotInput::Existing(id))),
        (None, Some(lot)) => Ok(Some(VendorLotInput::New(new_vendor_lot(lot)?))),
        (None, None) => Ok(None),
    }
}

fn receipt_check(req: ReceiptCheckRequest) -> Result<ReceiptCheck, AppError> {
    let notes = req.notes.as_deref().and_then(normalize_optional_text);
    if !req.matched && (req.method.is_none() || notes.is_none()) {
        return Err(AppError::Validation(CHECK_MISMATCH_INCOMPLETE.into()));
    }
    Ok(ReceiptCheck {
        method: req.method,
        matched: req.matched,
        notes,
    })
}

fn new_line(req: GrLineRequest) -> Result<NewGrLine, AppError> {
    let target = match (req.po_line_id, req.item_id, req.uom_id) {
        (Some(id), None, None) => GrLineTarget::PoLine(id),
        (None, Some(item_id), Some(uom_id)) => GrLineTarget::Item { item_id, uom_id },
        _ => return Err(AppError::Validation(LINE_TARGET_INVALID.into())),
    };
    let received_qty = qty(req.received_qty)?;
    let invoice_qty = req.invoice_qty.map(qty).transpose()?;
    let unit_cost = match (target, req.unit_cost) {
        (_, Some(cost)) => Some(unit_cost(cost)?),
        (GrLineTarget::Item { .. }, None) => {
            return Err(AppError::Validation(UNIT_COST_REQUIRED.into()));
        }
        (GrLineTarget::PoLine(_), None) => None,
    };
    if let Some(cost) = unit_cost {
        check_line_amount(invoice_qty.unwrap_or(received_qty), cost)?;
    }
    Ok(NewGrLine {
        target,
        received_qty,
        invoice_qty,
        storage_bin_id: req.storage_bin_id,
        vendor_lot: vendor_lot_input(req.vendor_lot_id, req.new_vendor_lot)?,
        unit_cost,
        package_count: req.package_count.map(package_count).transpose()?,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
        check: req
            .check
            .map(receipt_check)
            .transpose()?
            .unwrap_or_default(),
        delivery_note_no: req
            .delivery_note_no
            .as_deref()
            .and_then(normalize_optional_text),
    })
}

pub struct GoodsReceiptService<R, ST>
where
    R: GoodsReceiptRepo,
    ST: ObjectStorage,
{
    repo: R,
    storage: ST,
}

impl<R, ST> GoodsReceiptService<R, ST>
where
    R: GoodsReceiptRepo,
    ST: ObjectStorage,
{
    pub fn new(repo: R, storage: ST) -> Self {
        Self { repo, storage }
    }

    pub async fn list(
        &self,
        _granted: Granted<GoodsReceiptView>,
        query: GoodsReceiptListQuery,
    ) -> Result<Page<GoodsReceiptResponse>, AppError> {
        super::check_date_range(query.date_from, query.date_to)?;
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
        _granted: Granted<GoodsReceiptView>,
        id: Uuid,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(GR_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<GoodsReceiptCreate>,
        actor: &Actor,
        req: CreateGoodsReceiptRequest,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        let received_by = user_id(actor)?;
        if req.lines.len() > MAX_LINES_PER_REQUEST {
            return Err(AppError::Validation(TOO_MANY_LINES.into()));
        }
        let seller_name = req.seller_name.as_deref().and_then(normalize_optional_text);
        match (req.source_type, req.vendor_id) {
            (GrSourceType::PurchaseOrder, None) => {
                return Err(AppError::Validation(PO_VENDOR_REQUIRED.into()));
            }
            (GrSourceType::Direct, None) if seller_name.is_none() => {
                return Err(AppError::Validation(SELLER_REQUIRED.into()));
            }
            _ => {}
        }
        let prefill = if req.po_ids.is_empty() {
            if !req.receiving_bin_ids.is_empty() {
                return Err(AppError::Validation(RECEIVING_BINS_WITHOUT_PREFILL.into()));
            }
            None
        } else {
            if req.source_type != GrSourceType::PurchaseOrder {
                return Err(AppError::Validation(PREFILL_ONLY_FOR_PO.into()));
            }
            if !req.lines.is_empty() {
                return Err(AppError::Validation(PREFILL_WITH_LINES.into()));
            }
            if req.po_ids.len() > MAX_PREFILL_ORDERS {
                return Err(AppError::Validation(TOO_MANY_ORDERS.into()));
            }
            let location_id = req
                .location_id
                .ok_or_else(|| AppError::Validation(PREFILL_LOCATION_REQUIRED.into()))?;
            let mut receiving_bin_ids = req.receiving_bin_ids;
            receiving_bin_ids.sort_unstable();
            receiving_bin_ids.dedup();
            if receiving_bin_ids.len() > MAX_RECEIVING_BINS {
                return Err(AppError::Validation(TOO_MANY_RECEIVING_BINS.into()));
            }
            Some(PoPrefill {
                po_ids: req.po_ids,
                location_id,
                receiving_bin_ids,
            })
        };
        let currency = req.currency.or(prefill.is_none().then_some(Currency::Vnd));
        let exchange_rate = rate(req.exchange_rate)?;
        match (currency, exchange_rate) {
            (Some(Currency::Vnd), Some(r)) if r != Decimal::ONE => {
                return Err(AppError::Validation(VND_RATE_MUST_BE_ONE.into()));
            }
            (Some(Currency::Usd), None) if req.source_type == GrSourceType::Direct => {
                return Err(AppError::Validation(USD_RATE_REQUIRED.into()));
            }
            _ => {}
        }
        let receipt = NewGoodsReceipt {
            source_type: req.source_type,
            vendor_id: req.vendor_id,
            seller_name,
            invoice_no: req.invoice_no.as_deref().and_then(normalize_optional_text),
            invoice_date: req.invoice_date.map(check_invoice_date).transpose()?,
            delivery_note_no: req
                .delivery_note_no
                .as_deref()
                .and_then(normalize_optional_text),
            received_at: req.received_at.map(check_received_at).transpose()?,
            currency,
            exchange_rate: exchange_rate.filter(|_| req.source_type == GrSourceType::Direct),
            extra_cost: req
                .extra_cost
                .map(|c| check_decimal(c, MONEY_LIMIT, INVALID_EXTRA_COST))
                .transpose()?
                .unwrap_or_default(),
            extra_cost_notes: req
                .extra_cost_notes
                .as_deref()
                .and_then(normalize_optional_text),
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            received_by,
            prefill,
            lines: req
                .lines
                .into_iter()
                .map(new_line)
                .collect::<Result<_, _>>()?,
        };
        let detail = map_write(
            self.repo.create(receipt, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), gr_id = %detail.receipt.id,
            gr_number = %detail.receipt.gr_number, lines = detail.lines.len(),
            "đã tạo phiếu nhập kho"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<GoodsReceiptUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateGoodsReceiptRequest,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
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
        let patch = GoodsReceiptPatch {
            seller_name: req.seller_name.as_deref().map(normalize_optional_text),
            invoice_no: req.invoice_no.as_deref().map(normalize_optional_text),
            invoice_date: req
                .invoice_date
                .map(|d| d.map(check_invoice_date).transpose())
                .transpose()?,
            delivery_note_no: req.delivery_note_no.as_deref().map(normalize_optional_text),
            received_at: req.received_at.map(check_received_at).transpose()?,
            currency: req.currency,
            exchange_rate,
            extra_cost: req
                .extra_cost
                .map(|c| check_decimal(c, MONEY_LIMIT, INVALID_EXTRA_COST))
                .transpose()?,
            extra_cost_notes: req.extra_cost_notes.as_deref().map(normalize_optional_text),
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo.update(id, patch, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), gr_id = %id, "đã sửa phiếu nhập kho");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<GoodsReceiptDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), gr_id = %id, "đã xoá phiếu nhập kho nháp");
        Ok(())
    }

    pub async fn add_line(
        &self,
        _granted: Granted<GoodsReceiptUpdate>,
        actor: &Actor,
        gr_id: Uuid,
        req: GrLineRequest,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        let line = new_line(req)?;
        let detail = map_write(
            self.repo.add_line(gr_id, line, &actor.audit_id()).await?,
            Op::EditLines,
        )?;
        tracing::info!(actor = %actor.audit_id(), gr_id = %gr_id, "đã thêm dòng phiếu nhập kho");
        Ok(detail.into())
    }

    pub async fn update_line(
        &self,
        _granted: Granted<GoodsReceiptUpdate>,
        actor: &Actor,
        gr_id: Uuid,
        line_id: Uuid,
        req: UpdateGrLineRequest,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        let vendor_lot = match (req.vendor_lot_id, req.new_vendor_lot) {
            (Some(_), Some(_)) => return Err(AppError::Validation(VENDOR_LOT_BOTH.into())),
            (Some(existing), None) => Some(existing.map(VendorLotInput::Existing)),
            (None, Some(lot)) => Some(Some(VendorLotInput::New(new_vendor_lot(lot)?))),
            (None, None) => None,
        };
        let received_qty = req.received_qty.map(qty).transpose()?;
        let invoice_qty = req.invoice_qty.map(qty).transpose()?;
        let unit_cost = req.unit_cost.map(unit_cost).transpose()?;
        if let (Some(q), Some(c)) = (invoice_qty, unit_cost) {
            check_line_amount(q, c)?;
        }
        let patch = GrLinePatch {
            storage_bin_id: req.storage_bin_id,
            uom_id: req.uom_id,
            received_qty,
            invoice_qty,
            vendor_lot,
            unit_cost,
            package_count: req
                .package_count
                .map(|p| p.map(package_count).transpose())
                .transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
            check: req.check.map(receipt_check).transpose()?,
            delivery_note_no: req.delivery_note_no.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update_line(gr_id, line_id, patch, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), gr_id = %gr_id, line_id = %line_id,
            "đã sửa dòng phiếu nhập kho"
        );
        Ok(detail.into())
    }

    pub async fn delete_line(
        &self,
        _granted: Granted<GoodsReceiptUpdate>,
        actor: &Actor,
        gr_id: Uuid,
        line_id: Uuid,
    ) -> Result<(), AppError> {
        map_write(
            self.repo
                .delete_line(gr_id, line_id, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), gr_id = %gr_id, line_id = %line_id,
            "đã xoá dòng phiếu nhập kho"
        );
        Ok(())
    }

    pub async fn reorder_lines(
        &self,
        _granted: Granted<GoodsReceiptUpdate>,
        actor: &Actor,
        gr_id: Uuid,
        req: ReorderLinesRequest,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        let detail = map_write(
            self.repo
                .reorder_lines(gr_id, req.line_ids, &actor.audit_id())
                .await?,
            Op::EditLines,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), gr_id = %gr_id,
            "đã sắp xếp lại dòng phiếu nhập kho"
        );
        Ok(detail.into())
    }

    pub async fn post(
        &self,
        _granted: Granted<GoodsReceiptPost>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(self.repo.post(id, user, &actor.audit_id()).await?, Op::Post)?;
        tracing::info!(
            actor = %actor.audit_id(), gr_id = %id, lines = detail.lines.len(),
            "đã ghi sổ phiếu nhập kho"
        );
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<GoodsReceiptPost>,
        actor: &Actor,
        id: Uuid,
        req: CancelStockDocRequest,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), gr_id = %id, "đã huỷ phiếu nhập kho");
        Ok(detail.into())
    }

    pub async fn upload_invoice_file(
        &self,
        _granted: Granted<GoodsReceiptUpdate>,
        actor: &Actor,
        id: Uuid,
        original_name: Option<String>,
        bytes: Vec<u8>,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        let user = user_id(actor)?;
        if bytes.len() > MAX_COA_BYTES {
            return Err(AppError::Validation(INVOICE_FILE_TOO_LARGE.into()));
        }
        let (kind, bytes) = tokio::task::spawn_blocking(move || coa::process(bytes))
            .await
            .map_err(|e| AppError::Internal(format!("tác vụ xử lý file hoá đơn lỗi: {e}")))?
            .map_err(file_error)?;

        let file_id = Uuid::now_v7();
        let destination = format!("goods-receipts/{id}/invoice");
        let file_name = format!("{file_id}.{}", kind.extension());
        let key = format!("{destination}/{file_name}");
        let file = NewCoaFile {
            file_id,
            destination,
            file_name,
            original_name: document_file_name(
                &clean_file_name(original_name, "hoa-don"),
                kind.extension(),
            ),
            mime_type: kind.mime_type(),
            size: bytes.len() as i64,
        };
        if let Err(e) = self
            .storage
            .put_private(&key, bytes, kind.mime_type())
            .await
        {
            tracing::error!(gr_id = %id, "upload file hoá đơn lên storage lỗi: {e}");
            self.discard(&key).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }
        match self.repo.attach_invoice_file(id, file, user).await {
            Ok(written) => match map_write(written, Op::InvoiceFile) {
                Ok(detail) => {
                    tracing::info!(%user, gr_id = %id, %file_id, "đã gắn file hoá đơn");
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

    pub async fn remove_invoice_file(
        &self,
        _granted: Granted<GoodsReceiptUpdate>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<GoodsReceiptDetailResponse, AppError> {
        let detail = map_write(
            self.repo.remove_invoice_file(id, &actor.audit_id()).await?,
            Op::InvoiceFile,
        )?;
        tracing::info!(actor = %actor.audit_id(), gr_id = %id, "đã gỡ file hoá đơn");
        Ok(detail.into())
    }

    pub async fn download_invoice_file(
        &self,
        _granted: Granted<GoodsReceiptView>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<DocumentDownloadResponse, AppError> {
        let file = self
            .repo
            .find(id)
            .await?
            .ok_or_else(|| AppError::NotFound(GR_NOT_FOUND.into()))?
            .receipt
            .invoice_file
            .ok_or_else(|| AppError::NotFound(NO_INVOICE_FILE.into()))?;
        let url = self
            .storage
            .presign_private_get(
                &file.key,
                DOWNLOAD_TTL,
                &file.mime_type,
                &content_disposition(true, &file.original_name),
            )
            .await
            .map_err(|e| AppError::Internal(format!("ký URL tải file hoá đơn: {e}")))?;
        tracing::info!(actor = %actor.audit_id(), gr_id = %id, "cấp URL tải file hoá đơn");
        Ok(url.into())
    }

    async fn discard(&self, key: &str) {
        if let Err(e) = self.storage.delete_private(&[key.to_owned()]).await {
            tracing::warn!(%key, "không xoá được file hoá đơn mồ côi: {e}");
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

#[cfg(test)]
mod tests {
    use std::{sync::Mutex, time::Duration as StdDuration};

    use domain::{
        entities::goods_receipt::GoodsReceiptRecord,
        entities::{goods_receipt::GoodsReceiptDetail, purchase_order::PoStatus},
        pagination::{PageRequest, Paged},
        repositories::{RepoError, goods_receipt::GoodsReceiptFilter},
        storage::{PresignedUrl, StorageError},
    };
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct FakeReceipts {
        created: Mutex<Vec<NewGoodsReceipt>>,
        patches: Mutex<Vec<GoodsReceiptPatch>>,
        line_patches: Mutex<Vec<GrLinePatch>>,
        attached: Mutex<Vec<NewCoaFile>>,
        result: Option<GrWrite<()>>,
    }

    impl FakeReceipts {
        fn answer<T>(&self) -> GrWrite<T> {
            match self.result.clone().unwrap_or(GrWrite::NotFound) {
                GrWrite::Done(()) => panic!("fake không dựng chi tiết phiếu"),
                GrWrite::NotFound => GrWrite::NotFound,
                GrWrite::LineNotFound => GrWrite::LineNotFound,
                GrWrite::LinesChanged => GrWrite::LinesChanged,
                GrWrite::WrongStatus(s) => GrWrite::WrongStatus(s),
                GrWrite::VendorNotFound => GrWrite::VendorNotFound,
                GrWrite::VendorInactive => GrWrite::VendorInactive,
                GrWrite::LinesRejected(r) => GrWrite::LinesRejected(r),
                GrWrite::PrefillRejected(r) => GrWrite::PrefillRejected(r),
                GrWrite::PoNotFound => GrWrite::PoNotFound,
                GrWrite::OrdersRejected(r) => GrWrite::OrdersRejected(r),
                GrWrite::NothingToReceive => GrWrite::NothingToReceive,
                GrWrite::ReceivingBinInvalid => GrWrite::ReceivingBinInvalid,
                GrWrite::ExchangeRateRequired => GrWrite::ExchangeRateRequired,
                GrWrite::RateFromOrders => GrWrite::RateFromOrders,
                GrWrite::CurrencyLocked => GrWrite::CurrencyLocked,
                GrWrite::NoLines => GrWrite::NoLines,
                GrWrite::InvoiceRequired => GrWrite::InvoiceRequired,
                GrWrite::Shortfall(s) => GrWrite::Shortfall(s),
                GrWrite::BinsCounting(b) => GrWrite::BinsCounting(b),
                GrWrite::NoInvoiceFile => GrWrite::NoInvoiceFile,
                GrWrite::Invoiced(v) => GrWrite::Invoiced(v),
            }
        }
    }

    impl GoodsReceiptRepo for FakeReceipts {
        async fn list(
            &self,
            _: &GoodsReceiptFilter,
            _: PageRequest,
        ) -> Result<Paged<GoodsReceiptRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<GoodsReceiptDetail>, RepoError> {
            Ok(None)
        }
        async fn create(
            &self,
            receipt: NewGoodsReceipt,
            _: &str,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            self.created.lock().unwrap().push(receipt);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            patch: GoodsReceiptPatch,
            _: &str,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<GrWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewGrLine,
            _: &str,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            patch: GrLinePatch,
            _: &str,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            self.line_patches.lock().unwrap().push(patch);
            Ok(self.answer())
        }
        async fn delete_line(&self, _: Uuid, _: Uuid, _: &str) -> Result<GrWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn reorder_lines(
            &self,
            _: Uuid,
            _: Vec<Uuid>,
            _: &str,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn post(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn attach_invoice_file(
            &self,
            _: Uuid,
            file: NewCoaFile,
            _: Uuid,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            self.attached.lock().unwrap().push(file);
            Ok(self.answer())
        }
        async fn remove_invoice_file(
            &self,
            _: Uuid,
            _: &str,
        ) -> Result<GrWrite<GoodsReceiptDetail>, RepoError> {
            Ok(self.answer())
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

    fn service(result: Option<GrWrite<()>>) -> GoodsReceiptService<FakeReceipts, FakeStorage> {
        GoodsReceiptService::new(
            FakeReceipts {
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

    fn direct_line(extra: serde_json::Value) -> serde_json::Value {
        let mut base = json!({
            "item_id": Uuid::now_v7(), "uom_id": Uuid::now_v7(), "received_qty": "10",
            "storage_bin_id": Uuid::now_v7(), "unit_cost": "25000"
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    fn create_req(body: serde_json::Value) -> CreateGoodsReceiptRequest {
        serde_json::from_value(body).unwrap()
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần 422, nhận {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_normalizes_header_and_lines() {
        let svc = service(None);
        let actor = user();
        let err = svc
            .create(
                grant(),
                &actor,
                create_req(json!({
                    "source_type": "DIRECT", "seller_name": "  Cô Ba chợ Kim Biên ",
                    "invoice_no": " 0001234 ", "notes": "  ",
                    "lines": [direct_line(json!({
                        "received_qty": "2.500", "package_count": 3,
                        "new_vendor_lot": {"vendor_lot_code": " b-01 ", "expiry_date": "2028-01"}
                    }))]
                })),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == GR_NOT_FOUND));
        let created = svc.repo.created.lock().unwrap();
        let r = &created[0];
        assert_eq!(r.seller_name.as_deref(), Some("Cô Ba chợ Kim Biên"));
        assert_eq!(r.invoice_no.as_deref(), Some("0001234"));
        assert_eq!(r.notes, None);
        assert_eq!(r.currency, Some(Currency::Vnd));
        assert_eq!(r.exchange_rate, None);
        assert_eq!(r.extra_cost, Decimal::ZERO);
        assert_eq!(Some(r.received_by), actor.user_id());
        let l = &r.lines[0];
        assert_eq!(l.received_qty.to_string(), "2.5");
        assert_eq!(l.package_count, Some(3));
        let Some(VendorLotInput::New(lot)) = &l.vendor_lot else {
            panic!("cần lô NCC khai báo kèm");
        };
        assert_eq!(lot.vendor_lot_code, "b-01");
        assert!(matches!(l.target, GrLineTarget::Item { .. }));
    }

    #[tokio::test]
    async fn create_rejects_inconsistent_requests() {
        let svc = service(None);
        let actor = user();
        let vendor = Uuid::now_v7();
        let po_line = |extra: serde_json::Value| {
            let mut base = json!({
                "po_line_id": Uuid::now_v7(), "received_qty": "1", "storage_bin_id": Uuid::now_v7()
            });
            base.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            base
        };
        let tomorrow = today_vn().succ_opt().unwrap();
        let later = Utc::now() + Duration::hours(1);
        for (body, message) in [
            (json!({"source_type": "PURCHASE_ORDER"}), PO_VENDOR_REQUIRED),
            (
                json!({"source_type": "DIRECT", "seller_name": " "}),
                SELLER_REQUIRED,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor, "po_ids": [Uuid::now_v7()]}),
                PREFILL_ONLY_FOR_PO,
            ),
            (
                json!({"source_type": "PURCHASE_ORDER", "vendor_id": vendor,
                       "po_ids": [Uuid::now_v7()], "location_id": Uuid::now_v7(),
                       "lines": [po_line(json!({}))]}),
                PREFILL_WITH_LINES,
            ),
            (
                json!({"source_type": "PURCHASE_ORDER", "vendor_id": vendor,
                       "po_ids": [Uuid::now_v7()]}),
                PREFILL_LOCATION_REQUIRED,
            ),
            (
                json!({"source_type": "PURCHASE_ORDER", "vendor_id": vendor,
                       "receiving_bin_ids": [Uuid::now_v7()]}),
                RECEIVING_BINS_WITHOUT_PREFILL,
            ),
            (
                json!({"source_type": "PURCHASE_ORDER", "vendor_id": vendor,
                       "po_ids": [Uuid::now_v7()], "location_id": Uuid::now_v7(),
                       "receiving_bin_ids": (0..6).map(|_| Uuid::now_v7()).collect::<Vec<_>>()}),
                TOO_MANY_RECEIVING_BINS,
            ),
            (
                json!({"source_type": "PURCHASE_ORDER", "vendor_id": vendor,
                       "lines": [po_line(json!({"item_id": Uuid::now_v7()}))]}),
                LINE_TARGET_INVALID,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor,
                       "lines": [direct_line(json!({"unit_cost": null}))]}),
                UNIT_COST_REQUIRED,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor,
                       "lines": [direct_line(json!({"vendor_lot_id": Uuid::now_v7(),
                           "new_vendor_lot": {"vendor_lot_code": "X"}}))]}),
                VENDOR_LOT_BOTH,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor,
                       "lines": [direct_line(json!({"new_vendor_lot": {"vendor_lot_code": "X",
                           "mfg_date": "2027-05", "expiry_date": "2027-05"}}))]}),
                EXPIRY_NOT_AFTER_MFG,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor, "exchange_rate": 2}),
                VND_RATE_MUST_BE_ONE,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor, "currency": "USD"}),
                USD_RATE_REQUIRED,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor, "received_at": later}),
                RECEIVED_AT_IN_FUTURE,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor, "invoice_date": tomorrow}),
                INVOICE_DATE_IN_FUTURE,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor, "extra_cost": "0.001"}),
                INVALID_EXTRA_COST,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor,
                       "lines": [direct_line(json!({"received_qty": "1000000000000"}))]}),
                INVALID_QTY,
            ),
            (
                json!({"source_type": "DIRECT", "vendor_id": vendor,
                       "lines": [direct_line(json!({"received_qty": "999999999",
                           "unit_cost": "99999999"}))]}),
                LINE_AMOUNT_TOO_LARGE,
            ),
        ] {
            let err = svc
                .create(grant(), &actor, create_req(body.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{body}");
        }
        assert!(svc.repo.created.lock().unwrap().is_empty());

        let err = svc
            .create(
                grant(),
                &Actor::System,
                create_req(json!({"source_type": "DIRECT", "seller_name": "A"})),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == USER_REQUIRED));
    }

    #[tokio::test]
    async fn prefill_leaves_currency_and_rate_to_the_orders() {
        let svc = service(None);
        let (po, location) = (Uuid::now_v7(), Uuid::now_v7());
        let _ = svc
            .create(
                grant(),
                &user(),
                create_req(json!({
                    "source_type": "PURCHASE_ORDER", "vendor_id": Uuid::now_v7(),
                    "po_ids": [po], "location_id": location
                })),
            )
            .await;
        let _ = svc
            .create(
                grant(),
                &user(),
                create_req(json!({
                    "source_type": "PURCHASE_ORDER", "vendor_id": Uuid::now_v7(),
                    "currency": "USD", "po_ids": [po], "location_id": location
                })),
            )
            .await;
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(created[0].currency, None);
        assert_eq!(created[1].currency, Some(Currency::Usd));
        assert_eq!(created[1].exchange_rate, None);
        let prefill = created[0].prefill.as_ref().unwrap();
        assert_eq!(
            (prefill.po_ids.as_slice(), prefill.location_id),
            (&[po][..], location)
        );
    }

    #[tokio::test]
    async fn patches_map_clearing_values_and_reject_bad_combinations() {
        let svc = service(None);
        let actor = user();
        let (id, line_id) = (Uuid::now_v7(), Uuid::now_v7());
        let patch = |v| serde_json::from_value::<UpdateGoodsReceiptRequest>(v).unwrap();
        let line_patch = |v| serde_json::from_value::<UpdateGrLineRequest>(v).unwrap();
        for (body, message) in [
            (json!({}), NOTHING_TO_UPDATE),
            (json!({"currency": "USD"}), USD_RATE_REQUIRED),
            (
                json!({"currency": "VND", "exchange_rate": 25000}),
                VND_RATE_MUST_BE_ONE,
            ),
        ] {
            let err = svc
                .update(grant(), &actor, id, patch(body))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message);
        }
        for (body, message) in [
            (json!({}), NOTHING_TO_UPDATE),
            (
                json!({"vendor_lot_id": null, "new_vendor_lot": {"vendor_lot_code": "X"}}),
                VENDOR_LOT_BOTH,
            ),
            (json!({"package_count": 0}), INVALID_PACKAGE_COUNT),
        ] {
            let err = svc
                .update_line(grant(), &actor, id, line_id, line_patch(body))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message);
        }

        let _ = svc
            .update(
                grant(),
                &actor,
                id,
                patch(json!({"invoice_date": null, "invoice_no": "", "seller_name": " B "})),
            )
            .await;
        let _ = svc
            .update_line(
                grant(),
                &actor,
                id,
                line_id,
                line_patch(json!({"vendor_lot_id": null, "package_count": null, "notes": ""})),
            )
            .await;
        let p = &svc.repo.patches.lock().unwrap()[0];
        assert_eq!(p.invoice_date, Some(None));
        assert_eq!(p.invoice_no, Some(None));
        assert_eq!(p.seller_name, Some(Some("B".into())));
        assert!(p.touches_draft_only_fields());
        let lp = &svc.repo.line_patches.lock().unwrap()[0];
        assert_eq!(lp.vendor_lot, Some(None));
        assert_eq!(lp.package_count, Some(None));
        assert_eq!(lp.notes, Some(None));
    }

    #[tokio::test]
    async fn results_map_to_vietnamese_messages_and_http_codes() {
        let actor = user();
        let id = Uuid::now_v7();
        let cancel = || CancelStockDocRequest {
            reason: "nhập nhầm NCC".into(),
        };

        let svc = service(Some(GrWrite::WrongStatus(StockDocStatus::Posted)));
        let body = serde_json::from_value(json!({"extra_cost": 10})).unwrap();
        let err = svc.update(grant(), &actor, id, body).await.unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == POSTED_EDITABLE_FIELDS));
        let err = svc.delete(grant(), &actor, id).await.unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == ONLY_DRAFT_DELETABLE));

        let svc = service(Some(GrWrite::LinesRejected(vec![
            (
                1,
                GrLineRejection::Po {
                    po_number: "PO2611-0001".into(),
                    reason: PoRejection::NotOpen(PoStatus::Received),
                },
            ),
            (
                3,
                GrLineRejection::OverReceipt {
                    po_number: "PO2611-0002".into(),
                    po_line_no: 2,
                    remaining: "7.5".parse().unwrap(),
                    uom_code: "THUNG".into(),
                },
            ),
            (4, GrLineRejection::BinTypeMismatch { requires_qc: true }),
        ])));
        let m = validation(svc.post(grant(), &actor, id).await.unwrap_err());
        assert_eq!(
            m,
            "Dòng 1: phiếu mua hàng PO2611-0001 đang ở trạng thái đã nhận đủ, không nhận hàng \
             được; Dòng 3: vượt số đặt của PO2611-0002 dòng 2 (còn nhận được 7.5 THUNG); \
             Dòng 4: hàng phải giữ lại (chờ QC hoặc đối chiếu không khớp) phải nhận vào vị trí tạm trữ"
        );

        let svc = service(Some(GrWrite::PrefillRejected(vec![(
            "PO2611-0003".into(),
            4,
            GrLineRejection::NoReceivingBin,
        )])));
        let m = validation(svc.post(grant(), &actor, id).await.unwrap_err());
        assert!(
            m.starts_with("PO2611-0003 dòng 4: kho nhận không có vị trí nhận phù hợp"),
            "{m}"
        );

        let svc = service(Some(GrWrite::OrdersRejected(vec![(
            "PO2611-0005".into(),
            PoRejection::CurrencyMismatch(Currency::Usd),
        )])));
        let m = validation(svc.post(grant(), &actor, id).await.unwrap_err());
        assert!(m.contains("PO2611-0005 dùng tiền USD"), "{m}");

        for (result, conflict) in [
            (GrWrite::NothingToReceive, NOTHING_TO_RECEIVE),
            (GrWrite::CurrencyLocked, CURRENCY_LOCKED),
            (GrWrite::RateFromOrders, RATE_FROM_ORDERS),
            (GrWrite::VendorInactive, VENDOR_INACTIVE),
        ] {
            let err = service(Some(result))
                .post(grant(), &actor, id)
                .await
                .unwrap_err();
            assert!(
                matches!(&err, AppError::Conflict(m) if m == conflict),
                "{err:?}"
            );
        }
        for (result, message) in [
            (GrWrite::InvoiceRequired, INVOICE_REQUIRED),
            (GrWrite::NoLines, NO_LINES),
            (GrWrite::PoNotFound, PREFILL_PO_NOT_FOUND),
            (GrWrite::ExchangeRateRequired, USD_RATE_REQUIRED),
            (GrWrite::ReceivingBinInvalid, RECEIVING_BIN_INVALID),
        ] {
            let err = service(Some(result))
                .post(grant(), &actor, id)
                .await
                .unwrap_err();
            assert_eq!(validation(err), message);
        }
        let err = service(Some(GrWrite::BinsCounting(vec!["K1/NL/TT".into()])))
            .cancel(grant(), &actor, id, cancel())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m.ends_with("K1/NL/TT")),
            "{err:?}"
        );
        let err = service(Some(GrWrite::Invoiced(vec![
            "VI2612-0001".into(),
            "VI2612-0002".into(),
        ])))
        .cancel(grant(), &actor, id, cancel())
        .await
        .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m)
                if m.contains("VI2612-0001, VI2612-0002") && m.contains("huỷ hoá đơn trước")),
            "{err:?}"
        );
        let err = service(Some(GrWrite::NoInvoiceFile))
            .remove_invoice_file(grant(), &actor, id)
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == NO_INVOICE_FILE));
    }

    #[tokio::test]
    async fn invoice_upload_checks_content_and_discards_orphans() {
        let svc = service(None);
        let actor = user();
        let id = Uuid::now_v7();
        let err = svc
            .upload_invoice_file(grant(), &actor, id, None, b"PK\x03\x04docx".to_vec())
            .await
            .unwrap_err();
        assert_eq!(validation(err), INVOICE_FILE_UNSUPPORTED);
        assert!(svc.storage.put.lock().unwrap().is_empty());

        let err = svc
            .upload_invoice_file(
                grant(),
                &actor,
                id,
                Some("Hoá đơn tháng 11.pdf".into()),
                b"%PDF-1.7\n...".to_vec(),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == GR_NOT_FOUND));
        let put = svc.storage.put.lock().unwrap().clone();
        assert_eq!(put.len(), 1);
        assert!(put[0].starts_with(&format!("goods-receipts/{id}/invoice/")));
        assert!(put[0].ends_with(".pdf"));
        assert_eq!(*svc.storage.deleted.lock().unwrap(), put);
        {
            let attached = svc.repo.attached.lock().unwrap();
            assert_eq!(attached[0].mime_type, "application/pdf");
            assert!(attached[0].original_name.ends_with(".pdf"));
        }

        let err = svc
            .upload_invoice_file(grant(), &Actor::System, id, None, b"%PDF-1.7".to_vec())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(_)));
    }
}
