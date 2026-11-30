//! Phiếu chuyển kho: nháp → ghi sổ (`TRANSFER_OUT` + `TRANSFER_IN`) → huỷ (bút toán đảo).
//!
//! - Mọi thao tác ghi khoá đầu phiếu `FOR UPDATE` trước. Chỉ phiếu nháp sửa được dòng.
//! - Kiểm tra dòng lúc ghi dòng và lặp lại lúc ghi sổ: lô tồn tại; hai vị trí tồn tại và khác
//!   nhau; vị trí đến dùng được, khu vực đúng loại hàng, loại vị trí hợp trạng thái QC hiện tại
//!   của lô; đơn vị dùng được của hàng.
//! - Chỉ lúc ghi sổ: vị trí không nằm trong phiếu kiểm kê đang đếm; thời điểm chuyển không trước
//!   lúc nhận lô; đủ tồn ở vị trí đi (gộp mọi dòng cùng lô + vị trí).

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        stock::{LotStatus, StockDocStatus, StockShortfall},
        stock_transfer::{StockTransferDetail, StockTransferRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockTransferSort {
    TransferNumber,
    TransferredAt,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for StockTransferSort {
    fn default_order(self) -> SortOrder {
        match self {
            StockTransferSort::Status => SortOrder::Asc,
            StockTransferSort::TransferNumber
            | StockTransferSort::TransferredAt
            | StockTransferSort::CreatedAt
            | StockTransferSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

/// `q`: số phiếu, lý do, ghi chú. Ngày theo giờ Việt Nam, cả 2 đầu.
#[derive(Debug, Clone)]
pub struct StockTransferFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    /// Chỉ phiếu có dòng của hàng / lô này.
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    /// Chỉ phiếu có dòng đi hoặc đến kho này.
    pub location_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockTransferSort>>,
}

/// Dòng gửi lên (số đã được application kiểm giới hạn cột). `uom_id` vắng → đơn vị chính.
#[derive(Debug, Clone)]
pub struct NewTransferLine {
    pub lot_id: Uuid,
    pub from_bin_id: Uuid,
    pub to_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub notes: Option<String>,
}

/// Dòng được đánh `line_no` 1, 2, 3… theo thứ tự.
#[derive(Debug, Clone)]
pub struct NewStockTransfer {
    /// `None` → lúc tạo phiếu.
    pub transferred_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewTransferLine>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị.
#[derive(Debug, Clone, Default)]
pub struct StockTransferPatch {
    pub transferred_at: Option<DateTime<Utc>>,
    pub reason: Option<Option<String>>,
    pub notes: Option<Option<String>>,
}

impl StockTransferPatch {
    pub fn is_empty(&self) -> bool {
        self.transferred_at.is_none() && self.reason.is_none() && self.notes.is_none()
    }
}

/// Không đổi được lô của dòng (xoá rồi thêm lại). Đổi `uom_id` → lấy lại hệ số.
#[derive(Debug, Clone, Default)]
pub struct TransferLinePatch {
    pub from_bin_id: Option<Uuid>,
    pub to_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl TransferLinePatch {
    pub fn is_empty(&self) -> bool {
        self.from_bin_id.is_none()
            && self.to_bin_id.is_none()
            && self.uom_id.is_none()
            && self.qty.is_none()
            && self.notes.is_none()
    }
}

/// Vì sao một dòng không ghi / ghi sổ được.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferLineRejection {
    LotNotFound,
    FromBinNotFound,
    ToBinNotFound,
    /// Vị trí đi trùng vị trí đến.
    SameBin,
    /// Vị trí đến, khu vực hoặc kho của nó đang tắt.
    ToBinInactive,
    /// Khu vực của vị trí đến không chứa loại hàng này.
    ToBinZoneMismatch,
    /// Loại vị trí đến không hợp trạng thái QC hiện tại của lô.
    ToBinTypeMismatch(LotStatus),
    /// Vị trí đi / đến đang nằm trong phiếu kiểm kê đang đếm (chỉ kiểm lúc ghi sổ).
    BinCounting,
    UomNotUsable,
    /// Hệ số về đơn vị chính có hơn 6 chữ số thập phân.
    FactorTooPrecise,
    /// Thời điểm chuyển trước lúc nhận lô (chỉ kiểm lúc ghi sổ).
    BeforeLotReceived,
}

/// Kết quả thao tác ghi trên phiếu chuyển kho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    /// Trạng thái hiện tại không cho thao tác này.
    WrongStatus(StockDocStatus),
    /// `(line_no, lý do)`. Khi tạo phiếu, `line_no` = thứ tự dòng trong request (từ 1).
    LinesRejected(Vec<(i32, TransferLineRejection)>),
    /// Ghi sổ phiếu chưa có dòng nào.
    NoLines,
    /// Ghi sổ: vị trí đi không đủ tồn. Huỷ: hàng ở vị trí đến đã xuất / chuyển tiếp.
    Shortfall(Vec<StockShortfall>),
    /// Huỷ: các vị trí (`kho/khu/vị trí`) đang kiểm kê.
    BinsCounting(Vec<String>),
}

pub trait StockTransferRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &StockTransferFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockTransferRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<StockTransferDetail>, RepoError>> + Send;

    /// Lấy số phiếu (`ST{YYMM}-{seq}`) trong cùng transaction. Mọi dòng hợp lệ, không thì
    /// rollback cả phiếu và báo mọi dòng sai một lần.
    fn create(
        &self,
        transfer: NewStockTransfer,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp.
    fn update(
        &self,
        id: Uuid,
        patch: StockTransferPatch,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp; xoá kèm các dòng.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<()>, RepoError>> + Send;

    /// Chỉ phiếu nháp. `line_no` = lớn nhất hiện có + 1.
    fn add_line(
        &self,
        transfer_id: Uuid,
        line: NewTransferLine,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        transfer_id: Uuid,
        line_id: Uuid,
        patch: TransferLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        transfer_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<()>, RepoError>> + Send;

    /// DRAFT → POSTED: kiểm tra lại mọi dòng (trạng thái lô ↔ vị trí đến theo lúc ghi sổ), đủ
    /// tồn, ghi bút toán tại `transferred_at`.
    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;

    /// POSTED → CANCELLED: đảo mọi bút toán của phiếu (hàng về lại vị trí đi).
    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<TransferWrite<StockTransferDetail>, RepoError>> + Send;
}
