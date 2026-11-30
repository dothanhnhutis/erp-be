//! Phiếu kiểm kê: nháp → bắt đầu đếm (khoá vị trí + chụp tồn sổ) → nhập số đếm → ghi sổ
//! (`ADJUSTMENT` cho dòng lệch) / huỷ.
//!
//! - Bắt đầu đếm khoá mọi vị trí trong phạm vi `FOR UPDATE` (chờ chứng từ đang ghi sổ trên các
//!   vị trí đó xong), từ chối nếu phạm vi chồng phiếu khác đang đếm, rồi chụp các (lô, vị trí)
//!   còn tồn thành dòng.
//! - Ghi sổ đòi mọi dòng đã đếm; bút toán đặt tại lúc ghi sổ.
//! - Huỷ khi đang đếm = mở khoá vị trí; huỷ sau ghi sổ = đảo bút toán.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        stock::StockShortfall,
        stock_count::{CountStatus, StockCountDetail, StockCountRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockCountSort {
    CountNumber,
    Status,
    StartedAt,
    CreatedAt,
    UpdatedAt,
}

impl SortField for StockCountSort {
    fn default_order(self) -> SortOrder {
        match self {
            StockCountSort::Status => SortOrder::Asc,
            StockCountSort::CountNumber
            | StockCountSort::StartedAt
            | StockCountSort::CreatedAt
            | StockCountSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

/// `q`: số phiếu, ghi chú. Ngày (lúc bắt đầu đếm, chưa đếm thì lúc tạo) theo giờ Việt Nam.
#[derive(Debug, Clone)]
pub struct StockCountFilter {
    pub q: Option<String>,
    pub status: Option<CountStatus>,
    pub location_id: Option<Uuid>,
    pub zone_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockCountSort>>,
}

/// Cả kho / một khu vực / một vị trí. Vị trí đòi khu vực.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountScope {
    pub location_id: Uuid,
    pub zone_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct NewStockCount {
    pub scope: CountScope,
    pub notes: Option<String>,
    pub created_by: Uuid,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị. Chỉ phiếu nháp.
#[derive(Debug, Clone, Default)]
pub struct StockCountPatch {
    pub scope: Option<CountScope>,
    pub notes: Option<Option<String>>,
}

impl StockCountPatch {
    pub fn is_empty(&self) -> bool {
        self.scope.is_none() && self.notes.is_none()
    }
}

/// Lô tìm thấy ngoài danh sách (lượng theo đơn vị chính).
#[derive(Debug, Clone)]
pub struct NewCountLine {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub counted_qty_base: Decimal,
    pub notes: Option<String>,
}

/// Nhập / sửa số đếm của một dòng.
#[derive(Debug, Clone, Default)]
pub struct CountLinePatch {
    pub counted_qty_base: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl CountLinePatch {
    pub fn is_empty(&self) -> bool {
        self.counted_qty_base.is_none() && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountScopeRejection {
    LocationNotFound,
    /// Khu vực không tồn tại hoặc không thuộc kho.
    ZoneNotInLocation,
    /// Vị trí không tồn tại hoặc không thuộc khu vực.
    BinNotInZone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountLineRejection {
    LotNotFound,
    BinNotFound,
    /// Vị trí ngoài phạm vi phiếu.
    BinOutOfScope,
    /// (Lô, vị trí) đã có ở dòng này — nhập số đếm vào dòng đó.
    Duplicate(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CountWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    WrongStatus(CountStatus),
    ScopeRejected(CountScopeRejection),
    LineRejected(CountLineRejection),
    /// Bắt đầu đếm: phạm vi không có vị trí nào.
    NoBins,
    /// Bắt đầu đếm: vị trí đã thuộc phiếu khác đang đếm. Huỷ phiếu đã ghi sổ: vị trí đang kiểm
    /// kê (phiếu khác).
    BinsCounting(Vec<String>),
    /// Ghi sổ: còn ngần ấy dòng chưa đếm.
    Uncounted(u64),
    /// Ghi sổ: dòng giảm vượt tồn. Huỷ: phần đã tăng đã bị xuất / chuyển bớt.
    Shortfall(Vec<StockShortfall>),
}

pub trait StockCountRepo: Send + Sync {
    fn list(
        &self,
        filter: &StockCountFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockCountRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<StockCountDetail>, RepoError>> + Send;

    /// Lấy số phiếu (`SC{YYMM}-{seq}`) trong cùng transaction.
    fn create(
        &self,
        count: NewStockCount,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp.
    fn update(
        &self,
        id: Uuid,
        patch: StockCountPatch,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<()>, RepoError>> + Send;

    /// DRAFT → COUNTING.
    fn start(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    /// Chỉ khi đang đếm. Dòng cuối cùng vừa được đếm → xếp thông báo "đã đếm xong".
    fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        patch: CountLinePatch,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    /// Chỉ khi đang đếm: lô tìm thấy ngoài danh sách (tồn sổ = tồn hiện tại, thường 0).
    fn add_line(
        &self,
        id: Uuid,
        line: NewCountLine,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    /// COUNTING → POSTED.
    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    /// COUNTING / POSTED → CANCELLED.
    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;
}
