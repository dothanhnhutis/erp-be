//! Phiếu nhập kho: nháp → ghi sổ (lô + bút toán `RECEIPT` + số đã nhận của PO) → huỷ (đảo).
//!
//! - Mọi thao tác ghi khoá đầu phiếu `FOR UPDATE` trước. Ghi sổ / huỷ khoá tiếp các PO (theo
//!   id) → dòng PO (theo id) → hàng hoá → vị trí → lô → tồn, nên hai phiếu nhận cùng dòng PO chạy
//!   nối tiếp và không nhận vượt.
//! - Kiểm tra dòng lúc ghi dòng và lặp lại lúc ghi sổ: hàng đang bật, có quản lý tồn kho, nằm
//!   trong danh sách hàng của NCC (nếu phiếu có NCC); vị trí dùng được, khu đúng loại hàng, loại
//!   vị trí hợp với QC ([`receipt_bin_allowed`](crate::entities::goods_receipt::receipt_bin_allowed));
//!   lô NCC đúng hàng + đúng NCC; dòng PO thuộc PO đang chờ nhận, cùng NCC, cùng loại tiền, không
//!   nhận vượt số còn lại (kể cả dung sai cấu hình).

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        goods_receipt::{GoodsReceiptDetail, GoodsReceiptRecord, GrSourceType},
        purchase_order::PoStatus,
        stock::{PartialDate, StockDocStatus, StockShortfall},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::{RepoError, stock::NewCoaFile},
};

/// Bộ đếm cấp số tuần tự → chỉ trùng khi dữ liệu bị sửa tay.
pub const UQ_GOODS_RECEIPTS_GR_NUMBER: &str = "uq_goods_receipts_gr_number";
/// Mua trực tiếp đã ghi sổ phải có số + ngày hoá đơn; số hoá đơn không được rỗng.
pub const CHK_GOODS_RECEIPTS_INVOICE: &str = "chk_goods_receipts_invoice";
/// Tiền VND phải có tỉ giá 1.
pub const CHK_GOODS_RECEIPTS_VND_RATE: &str = "chk_goods_receipts_vnd_rate";
/// Không có NCC thì phải có tên người bán.
pub const CHK_GOODS_RECEIPTS_SELLER: &str = "chk_goods_receipts_seller";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoodsReceiptSort {
    GrNumber,
    ReceivedAt,
    Status,
    /// Mã NCC; phiếu không có NCC luôn ở cuối.
    VendorCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for GoodsReceiptSort {
    fn default_order(self) -> SortOrder {
        match self {
            GoodsReceiptSort::Status | GoodsReceiptSort::VendorCode => SortOrder::Asc,
            GoodsReceiptSort::GrNumber
            | GoodsReceiptSort::ReceivedAt
            | GoodsReceiptSort::CreatedAt
            | GoodsReceiptSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

/// `q`: số phiếu, số hoá đơn, số phiếu giao hàng, tên người bán, mã / tên NCC (đã trim).
/// Ngày theo `received_at`, giờ Việt Nam, cả 2 đầu. `sort`: application luôn điền ít nhất 1 khoá.
#[derive(Debug, Clone)]
pub struct GoodsReceiptFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub source_type: Option<GrSourceType>,
    pub vendor_id: Option<Uuid>,
    /// Chỉ phiếu có dòng thuộc PO này.
    pub po_id: Option<Uuid>,
    /// Chỉ phiếu có dòng của hàng này.
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<GoodsReceiptSort>>,
}

// ---------------------------------------------------------------- ghi

/// Lô NCC khai báo kèm dòng; NCC = NCC của phiếu (không có NCC → lô NCC không có NCC). Đã có lô
/// NCC cùng (hàng, NCC, số lô) → dùng lại, nếu ngày / nhà sản xuất gửi kèm khớp với lô đó.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReceiptVendorLot {
    pub vendor_lot_code: String,
    pub manufacturer: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorLotInput {
    Existing(Uuid),
    New(NewReceiptVendorLot),
}

/// Dòng nhận gì: dòng PO (hàng + đơn vị + giá mặc định lấy từ dòng PO) hoặc hàng mua trực tiếp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrLineTarget {
    PoLine(Uuid),
    Item { item_id: Uuid, uom_id: Uuid },
}

/// Dòng gửi lên. Số đã được application kiểm tra giới hạn cột.
#[derive(Debug, Clone)]
pub struct NewGrLine {
    pub target: GrLineTarget,
    /// SL thực nhận khi kiểm lại (vào tồn / lô / thùng).
    pub received_qty: Decimal,
    /// SL theo hoá đơn (thành tiền, số đã nhận của PO, hoá đơn NCC). `None` → bằng `received_qty`.
    pub invoice_qty: Option<Decimal>,
    pub storage_bin_id: Uuid,
    pub vendor_lot: Option<VendorLotInput>,
    /// Theo đơn vị nhận, theo tiền của phiếu. `None` → đơn giá dòng PO (dòng mua trực tiếp luôn có).
    pub unit_cost: Option<Decimal>,
    pub package_count: Option<i32>,
    pub notes: Option<String>,
}

/// Điền sẵn phần còn lại của các dòng PO. Vị trí của mỗi dòng: vị trí trong `receiving_bin_ids`
/// cùng loại khu với hàng; không chọn → vị trí tạm trữ đang bật đầu tiên (theo mã khu, mã vị trí)
/// của kho `location_id` có khu đúng loại hàng.
#[derive(Debug, Clone)]
pub struct PoPrefill {
    pub po_ids: Vec<Uuid>,
    pub location_id: Uuid,
    /// Vị trí nhận mặc định, tối đa một vị trí mỗi loại khu; phải là vị trí tạm trữ đang bật
    /// của kho nhận.
    pub receiving_bin_ids: Vec<Uuid>,
}

/// `received_by` = user lập phiếu. Văn bản đã trim, rỗng → `None`.
///
/// Loại tiền: `currency` → của PO điền sẵn (phải cùng một loại) → VND. Tỉ giá: `exchange_rate`
/// → 1 nếu VND → tỉ giá chung của các PO điền sẵn → [`GrWrite::ExchangeRateRequired`].
#[derive(Debug, Clone)]
pub struct NewGoodsReceipt {
    pub source_type: GrSourceType,
    pub vendor_id: Option<Uuid>,
    pub seller_name: Option<String>,
    pub invoice_no: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub delivery_note_no: Option<String>,
    /// `None` → thời điểm tạo phiếu.
    pub received_at: Option<DateTime<Utc>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub extra_cost: Decimal,
    pub extra_cost_notes: Option<String>,
    pub notes: Option<String>,
    pub received_by: Uuid,
    /// Có thì `lines` phải rỗng (application kiểm).
    pub prefill: Option<PoPrefill>,
    /// Đánh `line_no` 1, 2, 3… theo thứ tự.
    pub lines: Vec<NewGrLine>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị. Phiếu đã ghi sổ chỉ sửa được số / ngày hoá
/// đơn, số phiếu giao hàng, ghi chú ([`GoodsReceiptPatch::touches_draft_only_fields`]).
/// Đổi loại tiền chỉ khi phiếu chưa có dòng; đổi sang VND mà không gửi tỉ giá → tỉ giá 1.
#[derive(Debug, Clone, Default)]
pub struct GoodsReceiptPatch {
    pub seller_name: Option<Option<String>>,
    pub invoice_no: Option<Option<String>>,
    pub invoice_date: Option<Option<NaiveDate>>,
    pub delivery_note_no: Option<Option<String>>,
    pub received_at: Option<DateTime<Utc>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub extra_cost: Option<Decimal>,
    pub extra_cost_notes: Option<Option<String>>,
    pub notes: Option<Option<String>>,
}

impl GoodsReceiptPatch {
    /// Có trường chỉ sửa được khi phiếu còn nháp (ảnh hưởng tới giá vốn / bút toán).
    pub fn touches_draft_only_fields(&self) -> bool {
        self.seller_name.is_some()
            || self.received_at.is_some()
            || self.currency.is_some()
            || self.exchange_rate.is_some()
            || self.extra_cost.is_some()
            || self.extra_cost_notes.is_some()
    }

    pub fn is_empty(&self) -> bool {
        !self.touches_draft_only_fields()
            && self.invoice_no.is_none()
            && self.invoice_date.is_none()
            && self.delivery_note_no.is_none()
            && self.notes.is_none()
    }
}

/// Không đổi được hàng / dòng PO của dòng (xoá rồi thêm lại). `uom_id` chỉ đổi được ở dòng mua
/// trực tiếp (dòng theo PO nhận theo đơn vị của dòng PO).
#[derive(Debug, Clone, Default)]
pub struct GrLinePatch {
    pub storage_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub received_qty: Option<Decimal>,
    pub invoice_qty: Option<Decimal>,
    pub vendor_lot: Option<Option<VendorLotInput>>,
    pub unit_cost: Option<Decimal>,
    pub package_count: Option<Option<i32>>,
    pub notes: Option<Option<String>>,
}

impl GrLinePatch {
    pub fn is_empty(&self) -> bool {
        self.storage_bin_id.is_none()
            && self.uom_id.is_none()
            && self.received_qty.is_none()
            && self.invoice_qty.is_none()
            && self.vendor_lot.is_none()
            && self.unit_cost.is_none()
            && self.package_count.is_none()
            && self.notes.is_none()
    }
}

/// Vì sao dòng PO không nhận được vào phiếu này.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoRejection {
    /// PO không ở trạng thái chờ nhận (đã xác nhận / nhận một phần).
    NotOpen(PoStatus),
    /// PO của NCC khác NCC của phiếu.
    OtherVendor,
    /// PO dùng loại tiền này, khác loại tiền của phiếu.
    CurrencyMismatch(Currency),
}

/// Vì sao một dòng không ghi / ghi sổ được.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrLineRejection {
    /// Lượng quá nhỏ để chia thành ngần ấy thùng (chỉ kiểm lúc ghi sổ).
    PackageCountTooHigh,
    ItemNotFound,
    ItemInactive,
    /// Hàng không quản lý tồn kho (vd nước RO tự sản xuất).
    ItemUntracked,
    /// Hàng không có trong danh sách hàng của NCC trên phiếu.
    ItemNotSupplied,
    BinNotFound,
    /// Vị trí, khu vực hoặc kho đang tắt.
    BinInactive,
    /// Khu vực của vị trí không chứa loại hàng này.
    BinZoneMismatch,
    /// Loại vị trí không hợp: hàng cần QC → tạm trữ; không cần QC → bảo quản / tạm trữ.
    BinTypeMismatch {
        requires_qc: bool,
    },
    /// Vị trí nằm trong phiếu kiểm kê đang đếm (chỉ kiểm lúc ghi sổ).
    BinCounting,
    UomNotUsable,
    /// Hệ số về đơn vị chính có hơn 6 chữ số thập phân.
    FactorTooPrecise,
    /// Dòng theo PO nhận theo đơn vị của dòng PO, không đổi được.
    UomFixedByPo,
    /// Lô NCC không tồn tại hoặc thuộc hàng khác.
    VendorLotNotFound,
    /// Lô NCC thuộc NCC khác NCC của phiếu.
    VendorLotOtherVendor,
    /// Đã có lô NCC cùng số lô nhưng khác ngày sản xuất / hạn dùng / nhà sản xuất.
    VendorLotConflict,
    PoLineNotFound,
    /// Phiếu theo PO: mọi dòng phải trỏ dòng PO.
    PoLineRequired,
    /// Phiếu mua trực tiếp không nhận dòng PO.
    PoLineNotAllowed,
    Po {
        po_number: String,
        reason: PoRejection,
    },
    /// Tổng nhận của dòng PO (đã nhận + các dòng của phiếu này) vượt số đặt (kể cả dung sai).
    /// `remaining` = còn nhận được, theo đơn vị của dòng.
    OverReceipt {
        po_number: String,
        po_line_no: i32,
        remaining: Decimal,
        uom_code: String,
    },
    /// Điền sẵn từ PO: kho nhận không có vị trí tạm trữ đang bật ở khu đúng loại hàng.
    NoReceivingBin,
}

/// Kết quả thao tác ghi trên phiếu nhập.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    /// Trạng thái hiện tại không cho thao tác này.
    WrongStatus(StockDocStatus),
    VendorNotFound,
    VendorInactive,
    /// `(line_no, lý do)`. Khi tạo phiếu, `line_no` = thứ tự dòng trong request (từ 1).
    LinesRejected(Vec<(i32, GrLineRejection)>),
    /// Điền sẵn từ PO: `(số PO, STT dòng PO, lý do)`.
    PrefillRejected(Vec<(String, i32, GrLineRejection)>),
    /// Điền sẵn: có id PO không tồn tại.
    PoNotFound,
    /// Điền sẵn: `(số PO, lý do)`.
    OrdersRejected(Vec<(String, PoRejection)>),
    /// Điền sẵn: các PO đã nhận đủ.
    NothingToReceive,
    /// Điền sẵn: vị trí nhận mặc định không phải vị trí tạm trữ đang bật của kho nhận, hoặc hai
    /// vị trí cùng một loại khu.
    ReceivingBinInvalid,
    /// Tiền USD mà không có tỉ giá (không gửi, các PO điền sẵn không cùng một tỉ giá).
    ExchangeRateRequired,
    /// Đổi loại tiền khi phiếu đã có dòng.
    CurrencyLocked,
    /// Ghi sổ phiếu chưa có dòng nào.
    NoLines,
    /// Ghi sổ phiếu mua trực tiếp thiếu số / ngày hoá đơn.
    InvoiceRequired,
    /// Huỷ: hàng của phiếu đã xuất / chuyển bớt.
    Shortfall(Vec<StockShortfall>),
    /// Huỷ: các vị trí (`kho/khu/vị trí`) đang kiểm kê.
    BinsCounting(Vec<String>),
    /// Gỡ file hoá đơn khi chưa có.
    NoInvoiceFile,
    /// Huỷ: phiếu đã có hoá đơn NCC chờ duyệt / đã ghi sổ (số nội bộ các hoá đơn).
    Invoiced(Vec<String>),
}

pub trait GoodsReceiptRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &GoodsReceiptFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<GoodsReceiptRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<GoodsReceiptDetail>, RepoError>> + Send;

    /// Lấy số phiếu (`GR{YYMM}-{seq}`) trong cùng transaction. NCC (nếu có) phải đang bật; mọi
    /// dòng hợp lệ, không thì rollback cả phiếu và báo mọi dòng sai một lần.
    fn create(
        &self,
        receipt: NewGoodsReceipt,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    /// Nháp: mọi trường của patch. Đã ghi sổ: chỉ hoá đơn, phiếu giao hàng, ghi chú.
    fn update(
        &self,
        id: Uuid,
        patch: GoodsReceiptPatch,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp; xoá kèm các dòng và file hoá đơn.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<()>, RepoError>> + Send;

    /// Chỉ phiếu nháp. `line_no` = lớn nhất hiện có + 1.
    fn add_line(
        &self,
        gr_id: Uuid,
        line: NewGrLine,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    /// Kiểm tra lại dòng sau khi áp `patch`.
    fn update_line(
        &self,
        gr_id: Uuid,
        line_id: Uuid,
        patch: GrLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        gr_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<()>, RepoError>> + Send;

    /// DRAFT → POSTED: kiểm tra lại mọi dòng + số còn lại của dòng PO, phân bổ chi phí mua, tạo lô,
    /// ghi bút toán `RECEIPT`, cộng số đã nhận vào dòng PO và tính lại trạng thái PO. Lô không cần
    /// QC: `user_id` được ghi là người duyệt.
    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    /// POSTED → CANCELLED: đảo mọi bút toán (lô phải còn nguyên ở vị trí nhận), trừ lại số đã nhận
    /// của dòng PO, tính lại trạng thái PO. Lô vẫn còn (tồn 0).
    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    /// Gắn file hoá đơn (thay file cũ) cho phiếu nháp / đã ghi sổ. Object đã ở trên storage.
    fn attach_invoice_file(
        &self,
        id: Uuid,
        file: NewCoaFile,
        uploader: Uuid,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;

    fn remove_invoice_file(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<GrWrite<GoodsReceiptDetail>, RepoError>> + Send;
}
