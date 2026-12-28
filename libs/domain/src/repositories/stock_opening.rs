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

#[derive(Debug, Clone)]
pub struct StockOpeningFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockOpeningSort>>,
}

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
    pub package_count: Option<i32>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewStockOpening {
    pub opening_date: NaiveDate,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewOpeningLine>,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpeningLineRejection {
    ItemNotFound,
    ItemInactive,
    ItemUntracked,
    BinNotFound,
    BinInactive,
    BinZoneMismatch,
    BinTypeMismatch,
    BinCounting,
    UomNotUsable,
    FactorTooPrecise,
    VendorLotNotFound,
    LotCodeTaken,
    LotCodeOtherItem,
    LotMismatch(i32),
    PackageCountTooHigh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpeningWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    WrongStatus(StockDocStatus),
    LinesRejected(Vec<(i32, OpeningLineRejection)>),
    NoLines,
    Shortfall(Vec<StockShortfall>),
    BinsCounting(Vec<String>),
}

pub trait StockOpeningRepo: Send + Sync {
    fn list(
        &self,
        filter: &StockOpeningFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockOpeningRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<StockOpeningDetail>, RepoError>> + Send;

    fn create(
        &self,
        opening: NewStockOpening,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: StockOpeningPatch,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        opening_id: Uuid,
        line: NewOpeningLine,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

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

    fn reorder_lines(
        &self,
        opening_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<OpeningWrite<StockOpeningDetail>, RepoError>> + Send;
}
