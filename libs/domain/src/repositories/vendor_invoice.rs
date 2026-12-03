//! Hoá đơn NCC: nháp → gửi ghi sổ (đối chiếu 3 bên; lệch → chờ duyệt) → ghi sổ (điều chỉnh giá vốn
//! lô) → huỷ (điều chỉnh ngược).
//!
//! - Mọi thao tác ghi khoá đầu hoá đơn `FOR UPDATE` trước. Gửi ghi sổ / duyệt / huỷ khoá tiếp
//!   phiếu nhập (theo id, `FOR SHARE`) → dòng phiếu nhập (theo id, `FOR UPDATE`) → lô (theo id,
//!   `FOR UPDATE`) → tồn của lô. Hai hoá đơn cùng dòng phiếu nhập chạy nối tiếp nên không lập
//!   vượt lượng nhận; huỷ phiếu nhập (khoá phiếu `FOR UPDATE`) chờ hoá đơn xong.
//! - Dung sai lệch giá / lượng là cấu hình của repo.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        stock::StockDocStatus,
        vendor_invoice::{
            InvoiceLineType, InvoiceMatch, InvoiceStatus, MatchStatus, UninvoicedLine,
            VendorInvoiceDetail, VendorInvoiceRecord,
        },
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::{RepoError, stock::NewCoaFile},
};

/// Trùng (NCC, ký hiệu, số hoá đơn).
pub const UQ_VENDOR_INVOICES_VENDOR_NUMBER: &str = "uq_vendor_invoices_vendor_number";
/// Bộ đếm cấp số tuần tự → chỉ trùng khi dữ liệu bị sửa tay.
pub const UQ_VENDOR_INVOICES_INVOICE_NUMBER: &str = "uq_vendor_invoices_invoice_number";
/// Tiền VND phải có tỉ giá 1.
pub const CHK_VENDOR_INVOICES_VND_RATE: &str = "chk_vendor_invoices_vnd_rate";
/// Hạn thanh toán trước ngày hoá đơn.
pub const CHK_VENDOR_INVOICES_DUE_DATE: &str = "chk_vendor_invoices_due_date";
/// Điều chỉnh giá vốn rơi vào kỳ kho đã khoá.
pub const CHK_LOT_COST_ADJUSTMENTS_PERIOD_CLOSED: &str = "chk_lot_cost_adjustments_period_closed";
/// Giá vốn sau điều chỉnh bị âm.
pub const CHK_LOT_COST_ADJUSTMENTS_COST: &str = "chk_lot_cost_adjustments_cost";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorInvoiceSort {
    InvoiceNumber,
    InvoiceDate,
    DueDate,
    Status,
    VendorCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for VendorInvoiceSort {
    fn default_order(self) -> SortOrder {
        match self {
            VendorInvoiceSort::Status | VendorInvoiceSort::VendorCode => SortOrder::Asc,
            VendorInvoiceSort::DueDate => SortOrder::Asc,
            VendorInvoiceSort::InvoiceNumber
            | VendorInvoiceSort::InvoiceDate
            | VendorInvoiceSort::CreatedAt
            | VendorInvoiceSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

/// `q`: số nội bộ, ký hiệu / số hoá đơn, mã / tên NCC (đã trim). Ngày theo `invoice_date`, cả 2
/// đầu. `sort`: application luôn điền ít nhất 1 khoá.
#[derive(Debug, Clone)]
pub struct VendorInvoiceFilter {
    pub q: Option<String>,
    pub status: Option<InvoiceStatus>,
    pub match_status: Option<MatchStatus>,
    pub vendor_id: Option<Uuid>,
    /// Chỉ hoá đơn có dòng thuộc phiếu nhập này.
    pub gr_id: Option<Uuid>,
    /// Chỉ hoá đơn có dòng của hàng này.
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<VendorInvoiceSort>>,
}

/// Dòng phiếu nhập theo PO còn lượng chưa lập hoá đơn. `q`: số phiếu nhập / PO, mã / tên hàng.
#[derive(Debug, Clone, Default)]
pub struct UninvoicedFilter {
    pub vendor_id: Option<Uuid>,
    pub gr_id: Option<Uuid>,
    pub q: Option<String>,
}

// ---------------------------------------------------------------- ghi

/// Dòng hoá đơn lập cho cái gì.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvoiceLineTarget {
    /// Dòng hàng: hàng + đơn vị lấy từ dòng phiếu nhập.
    GrLine(Uuid),
    /// Dòng phí / khác (`line_type` FREIGHT | OTHER), nội dung đã trim, không rỗng.
    Charge {
        line_type: InvoiceLineType,
        description: String,
    },
}

/// Dòng gửi lên. Số đã được application kiểm tra giới hạn cột.
#[derive(Debug, Clone)]
pub struct NewInvoiceLine {
    pub target: InvoiceLineTarget,
    pub qty: Decimal,
    /// Dòng hàng: `None` → đơn giá phiếu nhập. Dòng phí luôn có.
    pub unit_price: Option<Decimal>,
    /// `None` → VAT của dòng PO (dòng hàng) / 0.
    pub vat_rate_pct: Option<Decimal>,
    pub notes: Option<String>,
}

/// `created_by` = user lập. Văn bản đã trim, rỗng → `None`.
///
/// Loại tiền: `currency` → của các phiếu nhập điền sẵn (phải cùng một loại) → VND. Tỉ giá:
/// `exchange_rate` → 1 nếu VND → [`InvoiceWrite::ExchangeRateRequired`].
#[derive(Debug, Clone)]
pub struct NewVendorInvoice {
    pub vendor_id: Uuid,
    pub series: Option<String>,
    pub number: String,
    pub invoice_date: NaiveDate,
    pub received_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    /// Điền sẵn phần chưa lập hoá đơn của các phiếu nhập này; có thì `lines` rỗng (application kiểm).
    pub prefill_gr_ids: Vec<Uuid>,
    /// Đánh `line_no` 1, 2, 3… theo thứ tự.
    pub lines: Vec<NewInvoiceLine>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị. Hoá đơn chờ duyệt / đã ghi sổ chỉ sửa được
/// ngày nhận, hạn thanh toán, ghi chú ([`VendorInvoicePatch::touches_draft_only_fields`]).
/// Đổi loại tiền chỉ khi chưa có dòng; đổi sang VND mà không gửi tỉ giá → tỉ giá 1.
#[derive(Debug, Clone, Default)]
pub struct VendorInvoicePatch {
    pub series: Option<Option<String>>,
    pub number: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub received_date: Option<Option<NaiveDate>>,
    pub due_date: Option<Option<NaiveDate>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl VendorInvoicePatch {
    pub fn touches_draft_only_fields(&self) -> bool {
        self.series.is_some()
            || self.number.is_some()
            || self.invoice_date.is_some()
            || self.currency.is_some()
            || self.exchange_rate.is_some()
    }

    pub fn is_empty(&self) -> bool {
        !self.touches_draft_only_fields()
            && self.received_date.is_none()
            && self.due_date.is_none()
            && self.notes.is_none()
    }
}

/// Không đổi được dòng phiếu nhập / loại dòng (xoá rồi thêm lại). `description` chỉ dòng phí.
#[derive(Debug, Clone, Default)]
pub struct InvoiceLinePatch {
    pub qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub description: Option<String>,
    pub notes: Option<Option<String>>,
}

impl InvoiceLinePatch {
    pub fn is_empty(&self) -> bool {
        self.qty.is_none()
            && self.unit_price.is_none()
            && self.vat_rate_pct.is_none()
            && self.description.is_none()
            && self.notes.is_none()
    }
}

/// Vì sao một dòng không ghi được.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvoiceLineRejection {
    GrLineNotFound,
    /// Phiếu nhập chưa ghi sổ / đã huỷ.
    GrNotPosted {
        gr_number: String,
        status: StockDocStatus,
    },
    /// Phiếu nhập của NCC khác NCC của hoá đơn.
    OtherVendor {
        gr_number: String,
    },
    /// Dòng mua trực tiếp (không theo PO).
    NotFromPo {
        gr_number: String,
    },
    /// Phiếu nhập dùng loại tiền khác hoá đơn.
    CurrencyMismatch {
        gr_number: String,
        currency: Currency,
    },
    /// Dòng phiếu nhập đã có trong hoá đơn này.
    DuplicateGrLine {
        gr_number: String,
        line_no: i32,
    },
    /// Tổng lập hoá đơn vượt lượng nhận; `remaining` theo đơn vị nhận.
    OverInvoiced {
        gr_number: String,
        line_no: i32,
        remaining: Decimal,
        uom_code: String,
    },
    /// Sửa nội dung của dòng hàng / đổi lượng-giá không hợp lệ cho loại dòng.
    DescriptionNotAllowed,
}

/// File đính kèm hoá đơn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceFileKind {
    /// PDF / ảnh hoá đơn.
    Document,
    /// XML hoá đơn điện tử.
    Xml,
}

/// Kết quả thao tác ghi trên hoá đơn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvoiceWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    /// Trạng thái hiện tại không cho thao tác này.
    WrongStatus(InvoiceStatus),
    VendorNotFound,
    VendorInactive,
    /// `(line_no, lý do)`. Khi tạo, `line_no` = thứ tự dòng trong request (từ 1).
    LinesRejected(Vec<(i32, InvoiceLineRejection)>),
    /// Điền sẵn: có id phiếu nhập không tồn tại.
    GrNotFound,
    /// Điền sẵn: các phiếu nhập không còn gì chưa lập hoá đơn.
    NothingToInvoice,
    /// Điền sẵn: các phiếu nhập dùng nhiều loại tiền khác nhau.
    MixedCurrencies,
    /// Tiền USD mà không có tỉ giá.
    ExchangeRateRequired,
    /// Đổi loại tiền khi đã có dòng.
    CurrencyLocked,
    /// Gửi ghi sổ hoá đơn chưa có dòng hàng nào.
    NoGoodsLines,
    /// Gửi ghi sổ / duyệt: có dòng vi phạm luật cứng (bảng đối chiếu đầy đủ).
    MatchBlocked(Box<InvoiceMatch>),
    /// Người duyệt là người lập hoá đơn.
    SelfApproval,
    /// Gỡ / tải file khi chưa có.
    NoFile,
}

pub trait VendorInvoiceRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &VendorInvoiceFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<VendorInvoiceRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<VendorInvoiceDetail>, RepoError>> + Send;

    /// Lấy số nội bộ (`VI{YYMM}-{seq}`) trong cùng transaction. NCC phải đang bật; mọi dòng hợp
    /// lệ, không thì rollback và báo mọi dòng sai một lần.
    fn create(
        &self,
        invoice: NewVendorInvoice,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: VendorInvoicePatch,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    /// Chỉ nháp; xoá kèm dòng và file.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<()>, RepoError>> + Send;

    /// Chỉ nháp. `line_no` = lớn nhất hiện có + 1.
    fn add_line(
        &self,
        id: Uuid,
        line: NewInvoiceLine,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        patch: InvoiceLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<()>, RepoError>> + Send;

    /// Bảng đối chiếu PO – phiếu nhập – hoá đơn (mọi trạng thái). `None` = không có hoá đơn.
    fn match_lines(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<InvoiceMatch>, RepoError>> + Send;

    /// DRAFT → POSTED (khớp, hoặc lệch mà `can_approve` và `user_id` khác người lập: ghi luôn
    /// người duyệt) / PENDING_APPROVAL (lệch: xếp thông báo cho người duyệt). Ghi sổ = điều chỉnh
    /// giá vốn các lô.
    fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
        can_approve: bool,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    /// PENDING_APPROVAL → POSTED: người duyệt khác người lập; đối chiếu lại.
    fn approve(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    /// PENDING_APPROVAL → DRAFT kèm lý do.
    fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    /// POSTED → CANCELLED: mỗi điều chỉnh giá vốn của hoá đơn sinh một điều chỉnh ngược.
    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    /// Gắn file (thay file cũ cùng loại) cho hoá đơn chưa huỷ. Object đã ở trên storage.
    fn attach_file(
        &self,
        id: Uuid,
        kind: InvoiceFileKind,
        file: NewCoaFile,
        uploader: Uuid,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    fn remove_file(
        &self,
        id: Uuid,
        kind: InvoiceFileKind,
        actor: &str,
    ) -> impl Future<Output = Result<InvoiceWrite<VendorInvoiceDetail>, RepoError>> + Send;

    /// Theo ngày nhận cũ trước, rồi số phiếu, STT dòng.
    fn uninvoiced(
        &self,
        filter: &UninvoicedFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<UninvoicedLine>, RepoError>> + Send;
}
