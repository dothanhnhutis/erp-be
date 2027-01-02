use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        production::{
            BomStatus, MaterialShortage, ProductionOrderDetail, ProductionOrderRecord,
            ProductionOrderStatus, ProductionType,
        },
        stock::{LotStatus, StockDocStatus, StockShortfall},
        warehouse::BinType,
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const UQ_PRODUCTION_ORDERS_BATCH_NO: &str = "uq_production_orders_batch_no";
pub const CHK_STOCK_BALANCES_RESERVED: &str = "chk_stock_balances_reserved";
pub const CHK_LOTS_OWN_DATES: &str = "chk_lots_own_dates";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductionOrderSort {
    OrderNumber,
    PlannedStart,
    PlannedEnd,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for ProductionOrderSort {
    fn default_order(self) -> SortOrder {
        match self {
            ProductionOrderSort::Status => SortOrder::Asc,
            ProductionOrderSort::OrderNumber
            | ProductionOrderSort::PlannedStart
            | ProductionOrderSort::PlannedEnd
            | ProductionOrderSort::CreatedAt
            | ProductionOrderSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProductionOrderFilter {
    pub q: Option<String>,
    pub status: Option<ProductionOrderStatus>,
    pub production_type: Option<ProductionType>,
    pub item_id: Option<Uuid>,
    pub bom_id: Option<Uuid>,
    pub material_item_id: Option<Uuid>,
    pub planned_from: Option<NaiveDate>,
    pub planned_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<ProductionOrderSort>>,
}

#[derive(Debug, Clone)]
pub struct NewProductionOrder {
    pub bom_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub batch_no: Option<String>,
    pub market_lot_code: Option<String>,
    pub planned_qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub planned_start: NaiveDate,
    pub planned_end: NaiveDate,
    pub notes: Option<String>,
    pub created_by: Uuid,
}

#[derive(Debug, Clone, Default)]
pub struct ProductionOrderPatch {
    pub bom_id: Option<Uuid>,
    pub batch_no: Option<String>,
    pub market_lot_code: Option<Option<String>>,
    pub planned_qty: Option<Decimal>,
    pub uom_id: Option<Uuid>,
    pub planned_start: Option<NaiveDate>,
    pub planned_end: Option<NaiveDate>,
    pub notes: Option<Option<String>>,
}

impl ProductionOrderPatch {
    pub fn is_empty(&self) -> bool {
        self.market_lot_code.is_none() && self.only_market_lot_code()
    }

    pub fn only_market_lot_code(&self) -> bool {
        self.bom_id.is_none()
            && self.batch_no.is_none()
            && self.planned_qty.is_none()
            && self.uom_id.is_none()
            && self.planned_start.is_none()
            && self.planned_end.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone)]
pub struct ReservationRequest {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub qty_base: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReserveOutcome {
    pub detail: ProductionOrderDetail,
    pub shortages: Vec<MaterialShortage>,
}

#[derive(Debug, Clone)]
pub struct MaterialUsage {
    pub material_id: Uuid,
    pub used_qty_base: Option<Decimal>,
    pub damaged_qty_base: Option<Decimal>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CompletionInput {
    pub produced_qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub storage_bin_id: Uuid,
    pub completed_at: Option<DateTime<Utc>>,
    pub mfg_date: Option<NaiveDate>,
    pub expiry_date: Option<NaiveDate>,
    pub market_lot_code: Option<String>,
    pub package_count: Option<i32>,
    pub materials: Vec<MaterialUsage>,
    pub notes: Option<String>,
    pub user_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct NewReturnLine {
    pub material_id: Option<Uuid>,
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewProductionReturn {
    pub returned_at: Option<DateTime<Utc>>,
    pub notes: Option<String>,
    pub lines: Vec<NewReturnLine>,
    pub user_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReservationProblem {
    LotNotFound,
    NotAMaterial,
    LotStatus(LotStatus),
    LotExpired,
    LotRetestDue,
    BinNotFound,
    BinTypeNotAllowed,
    BinCounting,
    NotEnoughStock { available: Decimal },
    ExceedsRequirement { remaining: Decimal },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnLineProblem {
    MaterialNotFound,
    MaterialRequired,
    LotNotFound,
    ExceedsIssued { available: Decimal },
    BinNotFound,
    BinNotUsable,
    BinCounting,
    BinTypeNotAllowed,
    ZoneMismatch,
    UomNotUsable,
    FactorTooPrecise,
    BeforeIssued,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderProblem {
    BomNotFound,
    NoActiveBom,
    BomNotActive(BomStatus),
    BomNotEffective,
    ItemNotFound,
    BomItemMismatch,
    ItemInactive,
    UomNotUsable,
    FactorTooPrecise,
    BatchNoTaken,
    Reservation {
        index: i32,
        problem: ReservationProblem,
    },
    ReturnLine {
        line: i32,
        problem: ReturnLineProblem,
    },
    NoReturnLines,
    BinNotFound,
    BinNotUsable,
    BinCounting,
    BinTypeNotAllowed(BinType),
    ZoneMismatch,
    DraftIssues(Vec<String>),
    NothingIssued,
    MaterialNotFound(Uuid),
    UsageRequired {
        line_no: i32,
    },
    VarianceNotesRequired {
        line_no: i32,
        variance: Decimal,
    },
    MfgDateAfterCompletion,
    ExpiryNotAfterMfg(NaiveDate),
    ExpiryAfterBulk(NaiveDate),
    CompletedBeforeLastIssue,
    MaterialsNotReturned(Vec<(String, Decimal)>),
    InvalidPackageCount,
    ReservationWeighed,
    AbortLinesChanged,
    AbortReturnTooMuch {
        line: i32,
        available: Decimal,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionDefaults {
    pub production_type: ProductionType,
    pub shelf_life_months: Option<i32>,
    pub bulk_expiry_min: Option<NaiveDate>,
    pub mfg_date: NaiveDate,
    pub expiry_date: Option<NaiveDate>,
    pub market_lot_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderWrite<T> {
    Done(T),
    NotFound,
    WrongStatus(ProductionOrderStatus),
    Rejected(Vec<OrderProblem>),
    Shortfall(Vec<StockShortfall>),
    BinsCounting(Vec<String>),
    ReservationNotFound,
    ReturnNotFound,
    ReturnWrongStatus(StockDocStatus),
}

pub trait ProductionOrderRepo: Send + Sync {
    fn list(
        &self,
        filter: &ProductionOrderFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<ProductionOrderRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<ProductionOrderDetail>, RepoError>> + Send;

    fn materials_status(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<MaterialShortage>>, RepoError>> + Send;

    fn create(
        &self,
        order: NewProductionOrder,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: ProductionOrderPatch,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<()>, RepoError>> + Send;

    fn release(
        &self,
        id: Uuid,
        user_id: Uuid,
        reservations: Vec<ReservationRequest>,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ReserveOutcome>, RepoError>> + Send;

    fn reserve(
        &self,
        id: Uuid,
        user_id: Uuid,
        reservations: Vec<ReservationRequest>,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ReserveOutcome>, RepoError>> + Send;

    fn unreserve(
        &self,
        id: Uuid,
        reservation_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    fn create_return(
        &self,
        id: Uuid,
        ret: NewProductionReturn,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    fn cancel_return(
        &self,
        id: Uuid,
        return_id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    fn completion_defaults(
        &self,
        id: Uuid,
        mfg_date: Option<NaiveDate>,
    ) -> impl Future<Output = Result<Option<CompletionDefaults>, RepoError>> + Send;

    fn complete(
        &self,
        id: Uuid,
        input: CompletionInput,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;
}
