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

#[derive(Debug, Clone)]
pub struct StockAdjustmentFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub reason_code: Option<AdjustmentReason>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockAdjustmentSort>>,
}

#[derive(Debug, Clone)]
pub struct NewAdjustmentLine {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub qty_delta_base: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewStockAdjustment {
    pub adjusted_at: Option<DateTime<Utc>>,
    pub reason_code: AdjustmentReason,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewAdjustmentLine>,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjustmentLineRejection {
    LotNotFound,
    BinNotFound,
    BinInactive,
    BinZoneMismatch,
    WrongDirection(AdjustmentReason),
    BinCounting,
    BeforeLotReceived,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdjustmentWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    WrongStatus(StockDocStatus),
    LinesRejected(Vec<(i32, AdjustmentLineRejection)>),
    NoLines,
    Shortfall(Vec<StockShortfall>),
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

    fn reorder_lines(
        &self,
        adjustment_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError>> + Send;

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
