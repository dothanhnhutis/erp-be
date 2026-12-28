use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        customer_invoice::{
            CreditableLine, CustomerInvoiceDetail, CustomerInvoiceKind, CustomerInvoiceRecord,
            CustomerInvoiceStatus, InvoiceableLine,
        },
        payable::InvoicePaymentStatus,
        stock::StockDocStatus,
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const UQ_CUSTOMER_INVOICES_INVOICE_NUMBER: &str = "uq_customer_invoices_invoice_number";
pub const UIDX_CUSTOMER_INVOICES_SERIES_NUMBER: &str = "uidx_customer_invoices_series_number";
pub const CHK_CUSTOMER_INVOICES_VND_RATE: &str = "chk_customer_invoices_vnd_rate";
pub const CHK_CUSTOMER_INVOICES_DUE_DATE: &str = "chk_customer_invoices_due_date";
pub const CHK_CUSTOMER_INVOICES_NUMBER: &str = "chk_customer_invoices_number";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomerInvoiceSort {
    InvoiceNumber,
    InvoiceDate,
    DueDate,
    TotalAmount,
    TotalAmountVnd,
    Status,
    CustomerCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for CustomerInvoiceSort {
    fn default_order(self) -> SortOrder {
        match self {
            CustomerInvoiceSort::Status
            | CustomerInvoiceSort::CustomerCode
            | CustomerInvoiceSort::DueDate => SortOrder::Asc,
            CustomerInvoiceSort::InvoiceNumber
            | CustomerInvoiceSort::InvoiceDate
            | CustomerInvoiceSort::TotalAmount
            | CustomerInvoiceSort::TotalAmountVnd
            | CustomerInvoiceSort::CreatedAt
            | CustomerInvoiceSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CustomerInvoiceFilter {
    pub q: Option<String>,
    pub kind: Option<CustomerInvoiceKind>,
    pub status: Option<CustomerInvoiceStatus>,
    pub customer_id: Option<Uuid>,
    pub payment_status: Option<InvoicePaymentStatus>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<CustomerInvoiceSort>>,
}

#[derive(Debug, Clone, Default)]
pub struct InvoiceableFilter {
    pub customer_id: Option<Uuid>,
    pub q: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomerInvoiceLineTarget {
    IssueLine(Uuid),
    ReturnLine(Uuid),
    Other { description: String },
}

#[derive(Debug, Clone)]
pub struct NewCustomerInvoiceLine {
    pub target: CustomerInvoiceLineTarget,
    pub qty: Decimal,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewCustomerInvoice {
    pub kind: CustomerInvoiceKind,
    pub customer_id: Uuid,
    pub original_invoice_id: Option<Uuid>,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Option<Decimal>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub issue_ids: Vec<Uuid>,
    pub return_ids: Vec<Uuid>,
    pub lines: Vec<NewCustomerInvoiceLine>,
}

#[derive(Debug, Clone, Default)]
pub struct CustomerInvoicePatch {
    pub series: Option<Option<String>>,
    pub number: Option<Option<String>>,
    pub invoice_date: Option<NaiveDate>,
    pub due_date: Option<Option<NaiveDate>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl CustomerInvoicePatch {
    pub fn is_empty(&self) -> bool {
        self.series.is_none()
            && self.number.is_none()
            && self.invoice_date.is_none()
            && self.due_date.is_none()
            && self.currency.is_none()
            && self.exchange_rate.is_none()
            && self.amount.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct CustomerInvoiceLinePatch {
    pub qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub description: Option<String>,
    pub notes: Option<Option<String>>,
}

impl CustomerInvoiceLinePatch {
    pub fn is_empty(&self) -> bool {
        self.qty.is_none()
            && self.unit_price.is_none()
            && self.vat_rate_pct.is_none()
            && self.description.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewSettlement {
    pub invoice_id: Uuid,
    pub amount: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomerInvoiceLineRejection {
    IssueLineNotFound,
    IssueNotPosted {
        issue_number: String,
        status: StockDocStatus,
    },
    NotASale {
        issue_number: String,
    },
    OtherCustomer {
        doc_number: String,
    },
    CurrencyMismatch {
        so_number: String,
        currency: Currency,
    },
    DuplicateIssueLine {
        issue_number: String,
        line_no: i32,
    },
    OverInvoiced {
        issue_number: String,
        line_no: i32,
        remaining: Decimal,
        uom_code: String,
    },
    ReturnLineNotFound,
    ReturnNotPosted {
        return_number: String,
        status: StockDocStatus,
    },
    NotInOriginal {
        return_number: String,
        line_no: i32,
    },
    DuplicateReturnLine {
        return_number: String,
        line_no: i32,
    },
    OverCredited {
        return_number: String,
        line_no: i32,
        remaining: Decimal,
        uom_code: String,
    },
    WrongTarget,
    DescriptionNotAllowed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettlementRejection {
    InvoiceNotFound,
    Duplicate {
        invoice_number: String,
    },
    NotDebt {
        invoice_number: String,
    },
    NotPosted {
        invoice_number: String,
        status: CustomerInvoiceStatus,
    },
    OtherCustomer {
        invoice_number: String,
    },
    CurrencyMismatch {
        invoice_number: String,
        currency: Currency,
    },
    OverOutstanding {
        invoice_number: String,
        outstanding: Decimal,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomerInvoiceWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    LinesChanged,
    Stale,
    WrongStatus(CustomerInvoiceStatus),
    WrongKind(CustomerInvoiceKind),
    CustomerNotFound,
    CustomerInactive,
    OriginalNotFound,
    OriginalNotPosted(CustomerInvoiceStatus),
    OriginalNotInvoice,
    OriginalOtherCustomer,
    OriginalCurrency {
        currency: Currency,
        exchange_rate: Decimal,
    },
    LinesRejected(Vec<(i32, CustomerInvoiceLineRejection)>),
    IssueNotFound,
    ReturnNotFound,
    NothingToInvoice,
    MixedCurrencies,
    ExchangeRateRequired,
    CurrencyLocked,
    NumberRequired,
    NoLines,
    ZeroTotal,
    HasReceipts(Vec<String>),
    HasCreditNotes(Vec<String>),
    SettlementsExceed {
        requested: Decimal,
        available: Decimal,
    },
    SettlementsRejected(Vec<(i32, SettlementRejection)>),
}

pub trait CustomerInvoiceRepo: Send + Sync {
    fn list(
        &self,
        filter: &CustomerInvoiceFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<CustomerInvoiceRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<CustomerInvoiceDetail>, RepoError>> + Send;

    fn create(
        &self,
        invoice: NewCustomerInvoice,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: CustomerInvoicePatch,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<()>, RepoError>> + Send;

    fn add_line(
        &self,
        id: Uuid,
        line: NewCustomerInvoiceLine,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        patch: CustomerInvoiceLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<()>, RepoError>> + Send;

    fn reorder_lines(
        &self,
        id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError>> + Send;

    fn post(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError>> + Send;

    fn settle(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewSettlement>,
        actor: &str,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<CustomerInvoiceDetail>, RepoError>> + Send;

    fn invoiceable(
        &self,
        filter: &InvoiceableFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<InvoiceableLine>, RepoError>> + Send;

    fn creditable(
        &self,
        invoice_id: Uuid,
    ) -> impl Future<Output = Result<CustomerInvoiceWrite<Vec<CreditableLine>>, RepoError>> + Send;
}
