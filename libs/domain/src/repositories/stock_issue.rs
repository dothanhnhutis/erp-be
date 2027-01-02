use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        production::ProductionOrderStatus,
        sales_order::SoStatus,
        stock::{LotStatus, StockDocStatus, StockShortfall},
        stock_issue::{IssueType, PickedLot, StockIssueDetail, StockIssueRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const FK_STOCK_ISSUES_VENDOR: &str = "fk_stock_issues_vendor_id";
pub const FK_STOCK_ISSUES_PRODUCTION_ORDER: &str = "fk_stock_issues_production_order_id";
pub const CHK_STOCK_ISSUES_PRODUCTION_ORDER: &str = "chk_stock_issues_production_order";
pub const CHK_STOCK_ISSUES_RETURN_VENDOR: &str = "chk_stock_issues_return_vendor";
pub const CHK_STOCK_ISSUES_SALE_FIELDS: &str = "chk_stock_issues_sale_fields";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockIssueSort {
    IssueNumber,
    IssuedAt,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for StockIssueSort {
    fn default_order(self) -> SortOrder {
        match self {
            StockIssueSort::Status => SortOrder::Asc,
            StockIssueSort::IssueNumber
            | StockIssueSort::IssuedAt
            | StockIssueSort::CreatedAt
            | StockIssueSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StockIssueFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub issue_type: Option<IssueType>,
    pub vendor_id: Option<Uuid>,
    pub production_order_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub sales_order_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub delivery_status: Option<crate::entities::delivery::DeliveryStatus>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockIssueSort>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSubstitute {
    pub for_qty_base: Decimal,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct NewIssueLine {
    pub item_id: Uuid,
    pub lot_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub material_id: Option<Uuid>,
    pub sales_order_line_id: Option<Uuid>,
    pub notes: Option<String>,
    pub substitute: Option<NewSubstitute>,
}

#[derive(Debug, Clone)]
pub struct NewStockIssue {
    pub issue_type: IssueType,
    pub production_order_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub sales_order_id: Option<Uuid>,
    pub ship_address: Option<String>,
    pub counterparty: Option<String>,
    pub issued_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewIssueLine>,
}

#[derive(Debug, Clone, Default)]
pub struct StockIssuePatch {
    pub vendor_id: Option<Option<Uuid>>,
    pub customer_id: Option<Uuid>,
    pub ship_address: Option<Option<String>>,
    pub counterparty: Option<Option<String>>,
    pub issued_at: Option<DateTime<Utc>>,
    pub reason: Option<Option<String>>,
    pub notes: Option<Option<String>>,
}

impl StockIssuePatch {
    pub fn touches_sale_fields(&self) -> bool {
        self.customer_id.is_some() || self.ship_address.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.vendor_id.is_none()
            && !self.touches_sale_fields()
            && self.counterparty.is_none()
            && self.issued_at.is_none()
            && self.reason.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct IssueLinePatch {
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    pub notes: Option<Option<String>>,
    pub substitute_for_qty: Option<Decimal>,
    pub substitute_reason: Option<String>,
}

impl IssueLinePatch {
    pub fn is_empty(&self) -> bool {
        self.uom_id.is_none()
            && self.qty.is_none()
            && self.notes.is_none()
            && !self.touches_substitute()
    }

    pub fn touches_substitute(&self) -> bool {
        self.substitute_for_qty.is_some() || self.substitute_reason.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueLineRejection {
    ItemNotFound,
    LotNotFound,
    LotItemMismatch,
    BinNotFound,
    LotRequired,
    LotStatusNotAllowed(LotStatus),
    LotExpired,
    LotRetestDue,
    BinTypeNotAllowed,
    BinCounting,
    UomNotUsable,
    FactorTooPrecise,
    NotEnoughStock { available: Decimal },
    CannotSplit,
    BeforeLotReceived,
    MaterialRequired,
    MaterialNotFound,
    MaterialItemMismatch,
    MaterialNotAllowed,
    NotVerified,
    NotWeighed,
    VerifierIsWeigher,
    WeighNotAllowed,
    SalesLineRequired,
    SalesLineNotFound,
    SalesLineItemMismatch,
    SalesLineNotAllowed,
    OverDelivery { remaining: Decimal },
    ExpiredUseNotApproved,
    ExpiredUseNotAllowed,
    ExpiredUseNotNeeded,
    ExpiredInputUntested,
    SubstituteNotAllowed,
    SubstituteSameItem,
    SubstituteIsOutput,
    SubstituteTypeNotAllowed,
    SubstituteNotApproved,
    NotSubstitute,
    PackagingNotWeighed,
    NothingWeighed,
    WeighedByOther,
    AlreadyVerified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    WrongStatus(StockDocStatus),
    LinesRejected(Vec<(i32, IssueLineRejection)>),
    NoLines,
    Shortfall(Vec<StockShortfall>),
    BinsCounting(Vec<String>),
    OrderNotFound,
    OrderNotOpen(ProductionOrderStatus),
    SaleFieldsNotAllowed,
    CustomerRequired,
    CustomerNotFound,
    CustomerInactive,
    SalesOrderNotFound,
    SalesOrderNotOpen(SoStatus),
    SalesOrderCustomerMismatch,
    SalesOrderClosed(String),
    HasCustomerReturns(Vec<String>),
    HasCustomerInvoices(Vec<String>),
    HasWeighedLines,
    NoOpenWeighing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickOutcome {
    pub item: ItemRef,
    pub requested_qty_base: Decimal,
    pub picks: Vec<PickedLot>,
    pub short_qty_base: Decimal,
}

pub trait StockIssueRepo: Send + Sync {
    fn list(
        &self,
        filter: &StockIssueFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockIssueRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<StockIssueDetail>, RepoError>> + Send;

    fn create(
        &self,
        issue: NewStockIssue,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: StockIssuePatch,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<()>, RepoError>> + Send;

    fn add_lines(
        &self,
        issue_id: Uuid,
        lines: Vec<NewIssueLine>,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn add_line(
        &self,
        issue_id: Uuid,
        line: NewIssueLine,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        patch: IssueLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<()>, RepoError>> + Send;

    fn reorder_lines(
        &self,
        issue_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn weigh_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        uom_id: Option<Uuid>,
        qty: Decimal,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn verify_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn allow_expired_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn allow_substitute_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn suggest(
        &self,
        issue_type: IssueType,
        production_order_id: Option<Uuid>,
        at: DateTime<Utc>,
        lines: &[NewIssueLine],
    ) -> impl Future<Output = Result<Vec<Result<PickOutcome, IssueLineRejection>>, RepoError>> + Send;
}
