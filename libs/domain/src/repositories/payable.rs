use chrono::NaiveDate;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        payable::{PayableInvoice, VendorPayable},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayableInvoiceSort {
    InvoiceNumber,
    InvoiceDate,
    DueDate,
    VendorCode,
    OutstandingAmount,
}

impl SortField for PayableInvoiceSort {
    fn default_order(self) -> SortOrder {
        match self {
            PayableInvoiceSort::DueDate | PayableInvoiceSort::VendorCode => SortOrder::Asc,
            PayableInvoiceSort::InvoiceNumber
            | PayableInvoiceSort::InvoiceDate
            | PayableInvoiceSort::OutstandingAmount => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PayableInvoiceFilter {
    pub as_of: NaiveDate,
    pub q: Option<String>,
    pub vendor_id: Option<Uuid>,
    pub currency: Option<Currency>,
    pub overdue: Option<bool>,
    pub due_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<PayableInvoiceSort>>,
}

pub trait PayableRepo: Send + Sync {
    fn summary(
        &self,
        as_of: NaiveDate,
        q: Option<&str>,
    ) -> impl Future<Output = Result<Vec<VendorPayable>, RepoError>> + Send;

    fn invoices(
        &self,
        filter: &PayableInvoiceFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<PayableInvoice>, RepoError>> + Send;
}
