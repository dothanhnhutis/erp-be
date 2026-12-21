use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::production_plan::{
        DraftPurchaseOrder, PlanDetail, PlanRecord, PlanRequirements, PlanStatus,
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanSort {
    PlanNumber,
    FirstDate,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for PlanSort {
    fn default_order(self) -> SortOrder {
        match self {
            PlanSort::Status => SortOrder::Asc,
            PlanSort::PlanNumber
            | PlanSort::FirstDate
            | PlanSort::CreatedAt
            | PlanSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlanFilter {
    pub q: Option<String>,
    pub status: Option<PlanStatus>,
    pub sort: Vec<SortKey<PlanSort>>,
}

#[derive(Debug, Clone)]
pub struct NewPlanLine {
    pub bom_id: Uuid,
    pub qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub planned_date: NaiveDate,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PlanInput {
    pub title: Option<String>,
    pub include_incoming: bool,
    pub include_min_stock: bool,
    pub notes: Option<String>,
    pub lines: Vec<NewPlanLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanLineProblem {
    BomNotFound,
    BomNotActive,
    BomNotInEffect,
    UomNotUsable,
    FactorTooPrecise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanWrite<T> {
    Done(T),
    NotFound,
    WrongStatus(PlanStatus),
    Stale,
    NoLines,
    LinesRejected(Vec<(i32, PlanLineProblem)>),
}

#[derive(Debug, Clone)]
pub struct PlanPurchaseLine {
    pub item_id: Uuid,
    pub vendor_id: Uuid,
    pub qty_base: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanPurchaseProblem {
    NotInPlan,
    NotPurchasable,
    VendorNotFound,
    VendorInactive,
    NotSupplied,
    ItemInactive,
    QtyTooSmall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanPurchaseWrite {
    Done(Vec<DraftPurchaseOrder>),
    NotFound,
    WrongStatus(PlanStatus),
    Rejected(Vec<(String, PlanPurchaseProblem)>),
}

pub trait ProductionPlanRepo: Send + Sync {
    fn list(
        &self,
        filter: &PlanFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<PlanRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<PlanDetail>, RepoError>> + Send;

    fn create(
        &self,
        input: PlanInput,
        created_by: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PlanWrite<PlanDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        input: PlanInput,
        actor: &str,
    ) -> impl Future<Output = Result<PlanWrite<PlanDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PlanWrite<()>, RepoError>> + Send;

    fn confirm(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PlanWrite<PlanDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PlanWrite<PlanDetail>, RepoError>> + Send;

    fn requirements(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<PlanRequirements>, RepoError>> + Send;

    fn create_purchase_orders(
        &self,
        id: Uuid,
        lines: Vec<PlanPurchaseLine>,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PlanPurchaseWrite, RepoError>> + Send;
}
