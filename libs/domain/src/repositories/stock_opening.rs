//! Phiếu tồn đầu kỳ: nháp → ghi sổ (tạo lô + bút toán `OPENING`) → huỷ (bút toán đảo).
//!
//! - Mọi thao tác ghi khoá đầu phiếu `FOR UPDATE` trước, nên kiểm tra trạng thái và đánh
//!   `line_no` không chạy chồng nhau. Chỉ phiếu nháp sửa được dòng.
//! - Kiểm tra từng dòng lúc ghi dòng và lặp lại lúc ghi sổ: hàng đang bật + có quản lý tồn kho;
//!   vị trí dùng được, khu vực đúng loại hàng, loại vị trí hợp trạng thái lô
//!   ([`opening_bin_allowed`](crate::entities::stock_opening::opening_bin_allowed)); đơn vị dùng
//!   được của hàng; lô NCC đúng hàng; mã lô chưa có trong hệ thống (hoặc chỉ thuộc phiếu đã huỷ).
//! - Chỉ lúc ghi sổ: các dòng cùng mã lô phải cùng hàng, giá vốn, trạng thái, lô NCC; vị trí
//!   không nằm trong phiếu kiểm kê đang đếm.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        stock::{LotStatus, StockDocStatus, StockShortfall},
        stock_opening::{StockOpeningDetail, StockOpeningRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

/// Hai phiếu ghi sổ đồng thời cùng tạo một mã lô mới → bên chậm gặp ràng buộc này.
pub const UQ_LOTS_LOT_CODE: &str = "uq_lots_lot_code";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockOpeningSort {
    OpeningNumber,
    OpeningDate,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for StockOpeningSort {
    fn default_order(self) -> SortOrder {
        match self {
            StockOpeningSort::Status => SortOrder::Asc,
            StockOpeningSort::OpeningNumber
            | StockOpeningSort::OpeningDate
            | StockOpeningSort::CreatedAt
            | StockOpeningSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

/// `q`: tìm trong số phiếu, ghi chú. `sort`: tầng application luôn điền ít nhất 1 khoá.
#[derive(Debug, Clone)]
pub struct StockOpeningFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    /// Chỉ phiếu có dòng của hàng này.
    pub item_id: Option<Uuid>,
    /// `opening_date` trong khoảng, tính cả 2 đầu.
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockOpeningSort>>,
}

/// Dòng gửi lên. Số đã được application kiểm tra giới hạn cột; mã lô đã chuẩn hoá (trim, viết
/// hoa, đúng định dạng, không trùng dạng mã hệ thống cấp).
#[derive(Debug, Clone)]
pub struct NewOpeningLine {
    pub item_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Uuid,
    pub qty: Decimal,
    pub lot_code: Option<String>,
    pub vendor_lot_id: Option<Uuid>,
    pub lot_status: LotStatus,
    pub unit_cost_vnd: Decimal,
    /// Số thùng (tạo thùng + mã thùng lúc ghi sổ).
    pub package_count: Option<i32>,
    pub notes: Option<String>,
}

/// Dòng được đánh `line_no` 1, 2, 3… theo thứ tự.
#[derive(Debug, Clone)]
pub struct NewStockOpening {
    pub opening_date: NaiveDate,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewOpeningLine>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị.
#[derive(Debug, Clone, Default)]
pub struct StockOpeningPatch {
    pub opening_date: Option<NaiveDate>,
    pub notes: Option<Option<String>>,
}

impl StockOpeningPatch {
    pub fn is_empty(&self) -> bool {
        self.opening_date.is_none() && self.notes.is_none()
    }
}

/// Không đổi được hàng của dòng (xoá rồi thêm lại). Đổi `uom_id` → lấy lại hệ số.
#[derive(Debug, Clone, Default)]
pub struct OpeningLinePatch {
    pub storage_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    pub lot_code: Option<Option<String>>,
    pub vendor_lot_id: Option<Option<Uuid>>,
    pub lot_status: Option<LotStatus>,
    pub unit_cost_vnd: Option<Decimal>,
    pub package_count: Option<Option<i32>>,
    pub notes: Option<Option<String>>,
}

impl OpeningLinePatch {
    pub fn is_empty(&self) -> bool {
        self.storage_bin_id.is_none()
            && self.uom_id.is_none()
            && self.qty.is_none()
            && self.lot_code.is_none()
            && self.vendor_lot_id.is_none()
            && self.lot_status.is_none()
            && self.unit_cost_vnd.is_none()
            && self.package_count.is_none()
            && self.notes.is_none()
    }
}

/// Vì sao một dòng không ghi / ghi sổ được.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpeningLineRejection {
    ItemNotFound,
    ItemInactive,
    /// Hàng không quản lý tồn kho (vd nước RO tự sản xuất).
    ItemUntracked,
    BinNotFound,
    /// Vị trí, khu vực hoặc kho đang tắt.
    BinInactive,
    /// Khu vực của vị trí không chứa loại hàng này.
    BinZoneMismatch,
    /// Loại vị trí không hợp trạng thái lô (vd lô chờ QC ở vị trí bảo quản).
    BinTypeMismatch,
    /// Vị trí đang nằm trong phiếu kiểm kê đang đếm (chỉ kiểm lúc ghi sổ).
    BinCounting,
    UomNotUsable,
    /// Hệ số về đơn vị chính có hơn 6 chữ số thập phân.
    FactorTooPrecise,
    /// Lô NCC không tồn tại hoặc thuộc hàng khác.
    VendorLotNotFound,
    /// Mã lô đã có trong hệ thống (lô đang dùng, không chỉ thuộc phiếu tồn đầu đã huỷ).
    LotCodeTaken,
    /// Mã lô đã dùng cho hàng khác (trong hệ thống hoặc ở dòng khác của phiếu).
    LotCodeOtherItem,
    /// Cùng mã lô với dòng `n` nhưng khác giá vốn, trạng thái hoặc lô NCC (chỉ kiểm lúc ghi sổ).
    LotMismatch(i32),
    /// Lượng quá nhỏ để chia thành ngần ấy thùng (chỉ kiểm lúc ghi sổ).
    PackageCountTooHigh,
}

/// Kết quả thao tác ghi trên phiếu tồn đầu kỳ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpeningWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    /// Trạng thái hiện tại không cho thao tác này.
    WrongStatus(StockDocStatus),
    /// `(line_no, lý do)`. Khi tạo phiếu, `line_no` = thứ tự dòng trong request (từ 1).
    LinesRejected(Vec<(i32, OpeningLineRejection)>),
    /// Ghi sổ phiếu chưa có dòng nào.
    NoLines,
    /// Huỷ: hàng của phiếu đã xuất / chuyển bớt.
    Shortfall(Vec<StockShortfall>),
    /// Huỷ: các vị trí (`kho/khu/vị trí`) đang kiểm kê.
    BinsCounting(Vec<String>),
}

pub trait StockOpeningRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &StockOpeningFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockOpeningRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<StockOpeningDetail>, RepoError>> + Send;

    /// Lấy số phiếu (`OB{YYMM}-{seq}`) trong cùng transaction. Mọi dòng hợp lệ, không thì
    /// rollback cả phiếu và báo mọi dòng sai một lần.
    fn create(
        &self,
        opening: NewStockOpening,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp.
    fn update(
        &self,
        id: Uuid,
        patch: StockOpeningPatch,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp; xoá kèm các dòng.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<()>, RepoError>> + Send;

    /// Chỉ phiếu nháp. `line_no` = lớn nhất hiện có + 1.
    fn add_line(
        &self,
        opening_id: Uuid,
        line: NewOpeningLine,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    /// Kiểm tra lại dòng sau khi áp `patch` (vị trí ↔ trạng thái lô, mã lô...).
    fn update_line(
        &self,
        opening_id: Uuid,
        line_id: Uuid,
        patch: OpeningLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        opening_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<()>, RepoError>> + Send;

    /// DRAFT → POSTED: kiểm tra lại mọi dòng, tạo / dùng lại lô, ghi bút toán `OPENING`.
    /// Lô đã duyệt / loại: `user_id` được ghi là người duyệt / loại.
    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    /// POSTED → CANCELLED: đảo mọi bút toán của phiếu. Lô vẫn còn (tồn 0).
    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;
}
