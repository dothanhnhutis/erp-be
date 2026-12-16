use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        stock::StockShortfall,
        stock_count::{CountStatus, StockCountDetail, StockCountRecord, StockCountScan},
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

#[derive(Debug, Clone)]
pub struct NewCountLine {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub counted_qty_base: Decimal,
    pub notes: Option<String>,
    pub package_code: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewCountScan {
    pub package_code: String,
    pub storage_bin_id: Option<Uuid>,
}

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
    ZoneNotInLocation,
    BinNotInZone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountLineRejection {
    LotNotFound,
    BinNotFound,
    BinOutOfScope,
    Duplicate(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CountScanRejection {
    PackageNotFound,
    PackageVoid,
    PackageOtherLot,
    AlreadyScanned { by: String, line_no: i32 },
    LotNotListed,
    ManyBins(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CountWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    WrongStatus(CountStatus),
    Stale,
    ScopeRejected(CountScopeRejection),
    LineRejected(CountLineRejection),
    ScanRejected(CountScanRejection),
    NoBins,
    BinsCounting(Vec<String>),
    Uncounted(u64),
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

    fn create(
        &self,
        count: NewStockCount,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: StockCountPatch,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<()>, RepoError>> + Send;

    fn start(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        revision: i32,
        patch: CountLinePatch,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    fn add_line(
        &self,
        id: Uuid,
        line: NewCountLine,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    fn scan_package(
        &self,
        id: Uuid,
        scan: NewCountScan,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountScan>, RepoError>> + Send;

    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<CountWrite<StockCountDetail>, RepoError>> + Send;
}
