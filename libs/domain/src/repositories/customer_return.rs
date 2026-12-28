use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        customer_return::{CustomerReturnDetail, CustomerReturnRecord, ReturnableLine},
        stock::{LotStatus, StockDocStatus, StockShortfall},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomerReturnSort {
    ReturnNumber,
    ReturnedAt,
    Status,
    CreatedAt,
}

impl SortField for CustomerReturnSort {
    fn default_order(self) -> SortOrder {
        match self {
            CustomerReturnSort::Status => SortOrder::Asc,
            CustomerReturnSort::ReturnNumber
            | CustomerReturnSort::ReturnedAt
            | CustomerReturnSort::CreatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CustomerReturnFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub customer_id: Option<Uuid>,
    pub sales_order_id: Option<Uuid>,
    pub issue_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub qc_pending: Option<bool>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<CustomerReturnSort>>,
}

#[derive(Debug, Clone)]
pub struct NewCustomerReturnLine {
    pub issue_line_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewCustomerReturn {
    pub issue_id: Uuid,
    pub returned_at: Option<DateTime<Utc>>,
    pub reason: String,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewCustomerReturnLine>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerReturnPatch {
    pub returned_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    pub notes: Option<Option<String>>,
}

impl CustomerReturnPatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerReturnLinePatch {
    pub storage_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl CustomerReturnLinePatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineDecision {
    Accept { notes: Option<String> },
    Reject { notes: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnLineRejection {
    IssueLineNotFound,
    BinNotFound,
    BinNotUsable,
    BinTypeNotAllowed,
    BinZoneMismatch,
    BinCounting,
    UomNotUsable,
    FactorTooPrecise,
    ExceedsIssued { returnable: Decimal },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    Stale,
    WrongStatus(StockDocStatus),
    IssueNotFound,
    IssueNotReturnable,
    BeforeIssued,
    LinesRejected(Vec<(i32, ReturnLineRejection)>),
    NoLines,
    AlreadyDecided,
    HasDecisions,
    LotNotReleased(LotStatus),
    BinsCounting(Vec<String>),
    Shortfall(Vec<StockShortfall>),
    HasCreditNotes(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Returnable {
    Lines(Vec<ReturnableLine>),
    IssueNotFound,
    IssueNotReturnable,
}

pub trait CustomerReturnRepo: Send + Sync {
    fn list(
        &self,
        filter: &CustomerReturnFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<CustomerReturnRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<CustomerReturnDetail>, RepoError>> + Send;

    fn returnable(
        &self,
        issue_id: Uuid,
    ) -> impl Future<Output = Result<Returnable, RepoError>> + Send;

    fn create(
        &self,
        ret: NewCustomerReturn,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<CustomerReturnDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: CustomerReturnPatch,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<CustomerReturnDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        id: Uuid,
        line: NewCustomerReturnLine,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<CustomerReturnDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        patch: CustomerReturnLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<CustomerReturnDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<()>, RepoError>> + Send;

    fn reorder_lines(
        &self,
        id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<CustomerReturnDetail>, RepoError>> + Send;

    fn post(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<CustomerReturnDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<CustomerReturnDetail>, RepoError>> + Send;

    fn decide(
        &self,
        id: Uuid,
        line_id: Uuid,
        decision: LineDecision,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReturnWrite<CustomerReturnDetail>, RepoError>> + Send;
}
