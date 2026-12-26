use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::production::{BomDetail, BomProblem, BomRecord, BomStatus, ProductionType},
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const CHK_BOM_LINES_NO_CYCLE: &str = "chk_bom_lines_no_cycle";
pub const EX_BOMS_ACTIVE_PERIOD: &str = "ex_boms_active_period";
pub const CHK_BOMS_APPROVER: &str = "chk_boms_approver";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BomSort {
    ItemCode,
    Version,
    Status,
    EffectiveFrom,
    CreatedAt,
    UpdatedAt,
}

impl SortField for BomSort {
    fn default_order(self) -> SortOrder {
        match self {
            BomSort::ItemCode | BomSort::Status => SortOrder::Asc,
            BomSort::Version | BomSort::EffectiveFrom | BomSort::CreatedAt | BomSort::UpdatedAt => {
                SortOrder::Desc
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct BomFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub component_item_id: Option<Uuid>,
    pub production_type: Option<ProductionType>,
    pub status: Option<BomStatus>,
    pub submitted: Option<bool>,
    pub effective_on: Option<NaiveDate>,
    pub sort: Vec<SortKey<BomSort>>,
}

#[derive(Debug, Clone)]
pub struct NewBomPhase {
    pub code: String,
}

#[derive(Debug, Clone)]
pub struct NewBomLine {
    pub phase_code: Option<String>,
    pub component_item_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub scrap_rate: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BomContent {
    pub phases: Vec<NewBomPhase>,
    pub lines: Vec<NewBomLine>,
    pub process_doc: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct NewBom {
    pub item_id: Uuid,
    pub production_type: ProductionType,
    pub output_qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub yield_rate: Decimal,
    pub effective_from: NaiveDate,
    pub effective_to: Option<NaiveDate>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub content: BomContent,
}

#[derive(Debug, Clone, Default)]
pub struct BomPatch {
    pub output_qty: Option<Decimal>,
    pub uom_id: Option<Uuid>,
    pub yield_rate: Option<Decimal>,
    pub effective_from: Option<NaiveDate>,
    pub effective_to: Option<Option<NaiveDate>>,
    pub notes: Option<Option<String>>,
}

impl BomPatch {
    pub fn is_empty(&self) -> bool {
        self.output_qty.is_none()
            && self.uom_id.is_none()
            && self.yield_rate.is_none()
            && self.effective_from.is_none()
            && self.effective_to.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BomWrite<T> {
    Done(T),
    NotFound,
    WrongStatus(BomStatus),
    Stale,
    Rejected(Vec<BomProblem>),
    NotSubmitted,
    AlreadySubmitted,
    SelfApproval,
    Overlap(Vec<BomRecord>),
    Cycle,
    InvalidPeriod,
}

pub trait BomRepo: Send + Sync {
    fn list(
        &self,
        filter: &BomFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<BomRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<BomDetail>, RepoError>> + Send;

    fn create(
        &self,
        bom: NewBom,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: BomPatch,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    fn replace_content(
        &self,
        id: Uuid,
        revision: i32,
        content: BomContent,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<()>, RepoError>> + Send;

    fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    fn obsolete(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    fn copy(
        &self,
        id: Uuid,
        effective_from: NaiveDate,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;
}
