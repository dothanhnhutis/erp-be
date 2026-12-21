use chrono::NaiveDate;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        customer_receipt::CustomerInvoiceKind,
        receivable::{CustomerReceivable, CustomerStatement, ReceivableInvoice},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceivableInvoiceSort {
    InvoiceNumber,
    InvoiceDate,
    DueDate,
    CustomerCode,
    OutstandingAmount,
}

impl SortField for ReceivableInvoiceSort {
    fn default_order(self) -> SortOrder {
        match self {
            ReceivableInvoiceSort::DueDate | ReceivableInvoiceSort::CustomerCode => SortOrder::Asc,
            ReceivableInvoiceSort::InvoiceNumber
            | ReceivableInvoiceSort::InvoiceDate
            | ReceivableInvoiceSort::OutstandingAmount => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReceivableInvoiceFilter {
    pub as_of: NaiveDate,
    pub q: Option<String>,
    pub customer_id: Option<Uuid>,
    pub kind: Option<CustomerInvoiceKind>,
    pub currency: Option<Currency>,
    pub overdue: Option<bool>,
    pub due_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<ReceivableInvoiceSort>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatementQuery {
    pub customer_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub currency: Option<Currency>,
}

pub trait ReceivableRepo: Send + Sync {
    fn summary(
        &self,
        as_of: NaiveDate,
        q: Option<&str>,
        customer_id: Option<Uuid>,
    ) -> impl Future<Output = Result<Vec<CustomerReceivable>, RepoError>> + Send;

    fn invoices(
        &self,
        filter: &ReceivableInvoiceFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<ReceivableInvoice>, RepoError>> + Send;

    fn statement(
        &self,
        query: StatementQuery,
    ) -> impl Future<Output = Result<Option<CustomerStatement>, RepoError>> + Send;
}
