//! Phiếu điều chỉnh tồn: nháp → ghi sổ (`ADJUSTMENT` theo giá vốn lô) → huỷ (đảo).
//!
//! - Mọi thao tác ghi khoá đầu phiếu `FOR UPDATE` trước. Chỉ phiếu nháp sửa được dòng.
//! - Kiểm tra dòng lúc ghi dòng và lặp lại lúc ghi sổ: lô / vị trí tồn tại; chiều lượng hợp lý
//!   do; dòng tăng tồn thì vị trí đang bật và khu vực đúng loại hàng.
//! - Chỉ lúc ghi sổ: vị trí không đang kiểm kê; thời điểm điều chỉnh không trước lúc nhận lô; dòng
//!   giảm đủ tồn (gộp mọi dòng cùng lô + vị trí).

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        stock::{StockDocStatus, StockShortfall},
        stock_adjustment::{AdjustmentReason, StockAdjustmentDetail, StockAdjustmentRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockAdjustmentSort {
    AdjustmentNumber,
    AdjustedAt,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for StockAdjustmentSort {
    fn default_order(self) -> SortOrder {
        match self {
            StockAdjustmentSort::Status => SortOrder::Asc,
            StockAdjustmentSort::AdjustmentNumber
            | StockAdjustmentSort::AdjustedAt
            | StockAdjustmentSort::CreatedAt
            | StockAdjustmentSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

/// `q`: số phiếu, lý do, ghi chú. Ngày theo giờ Việt Nam, cả 2 đầu.
#[derive(Debug, Clone)]
pub struct StockAdjustmentFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub reason_code: Option<AdjustmentReason>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    /// Chỉ phiếu có dòng ở kho này.
    pub location_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockAdjustmentSort>>,
}

/// Lượng chênh theo đơn vị chính (≠ 0; số đã được application kiểm giới hạn cột).
#[derive(Debug, Clone)]
pub struct NewAdjustmentLine {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub qty_delta_base: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewStockAdjustment {
    /// `None` → lúc tạo phiếu.
    pub adjusted_at: Option<DateTime<Utc>>,
    pub reason_code: AdjustmentReason,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewAdjustmentLine>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị. Đổi lý do → mọi dòng hiện có phải hợp chiều
/// của lý do mới.
#[derive(Debug, Clone, Default)]
pub struct StockAdjustmentPatch {
    pub adjusted_at: Option<DateTime<Utc>>,
    pub reason_code: Option<AdjustmentReason>,
    pub reason: Option<Option<String>>,
    pub notes: Option<Option<String>>,
}

impl StockAdjustmentPatch {
    pub fn is_empty(&self) -> bool {
        self.adjusted_at.is_none()
            && self.reason_code.is_none()
            && self.reason.is_none()
            && self.notes.is_none()
    }
}

/// Không đổi được lô / vị trí của dòng (xoá rồi thêm lại).
#[derive(Debug, Clone, Default)]
pub struct AdjustmentLinePatch {
    pub qty_delta_base: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl AdjustmentLinePatch {
    pub fn is_empty(&self) -> bool {
        self.qty_delta_base.is_none() && self.notes.is_none()
    }
}

/// Vì sao một dòng không ghi / ghi sổ được.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjustmentLineRejection {
    LotNotFound,
    BinNotFound,
    /// Dòng tăng tồn: vị trí, khu vực hoặc kho đang tắt.
    BinInactive,
    /// Dòng tăng tồn: khu vực không chứa loại hàng này.
    BinZoneMismatch,
    /// Chiều lượng không hợp lý do của phiếu.
    WrongDirection(AdjustmentReason),
    /// Vị trí đang kiểm kê (chỉ kiểm lúc ghi sổ).
    BinCounting,
    /// Thời điểm điều chỉnh trước lúc nhận lô (chỉ kiểm lúc ghi sổ).
    BeforeLotReceived,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdjustmentWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    WrongStatus(StockDocStatus),
    /// `(line_no, lý do)`. Khi tạo phiếu, `line_no` = thứ tự dòng trong request (từ 1).
    LinesRejected(Vec<(i32, AdjustmentLineRejection)>),
    NoLines,
    /// Ghi sổ: dòng giảm vượt tồn. Huỷ: phần đã tăng đã bị xuất / chuyển bớt.
    Shortfall(Vec<StockShortfall>),
    /// Huỷ: các vị trí (`kho/khu/vị trí`) đang kiểm kê.
    BinsCounting(Vec<String>),
}

pub trait StockAdjustmentRepo: Send + Sync {
    fn list(
        &self,
        filter: &StockAdjustmentFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockAdjustmentRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<StockAdjustmentDetail>, RepoError>> + Send;

    /// Lấy số phiếu (`SA{YYMM}-{seq}`) trong cùng transaction.
    fn create(
        &self,
        adjustment: NewStockAdjustment,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: StockAdjustmentPatch,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        adjustment_id: Uuid,
        line: NewAdjustmentLine,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        adjustment_id: Uuid,
        line_id: Uuid,
        patch: AdjustmentLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        adjustment_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<()>, RepoError>> + Send;

    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError>> + Send;
}
