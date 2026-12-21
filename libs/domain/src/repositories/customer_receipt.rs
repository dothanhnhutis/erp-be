use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        customer_receipt::{
            CustomerInvoiceKind, CustomerInvoiceStatus, CustomerReceiptDetail,
            CustomerReceiptRecord,
        },
        vendor_payment::{PaymentMethod, PaymentStatus},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::{RepoError, vendor_payment::NewAllocation},
};

pub const CHK_CUSTOMER_RECEIPTS_VND_RATE: &str = "chk_customer_receipts_vnd_rate";
pub const CHK_CUSTOMER_RECEIPTS_APPROVER: &str = "chk_customer_receipts_approver";
pub const UQ_CUSTOMER_RECEIPTS_RECEIPT_NUMBER: &str = "uq_customer_receipts_receipt_number";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomerReceiptSort {
    ReceiptNumber,
    ReceiptDate,
    Amount,
    AmountVnd,
    Status,
    CustomerCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for CustomerReceiptSort {
    fn default_order(self) -> SortOrder {
        match self {
            CustomerReceiptSort::Status | CustomerReceiptSort::CustomerCode => SortOrder::Asc,
            CustomerReceiptSort::ReceiptNumber
            | CustomerReceiptSort::ReceiptDate
            | CustomerReceiptSort::Amount
            | CustomerReceiptSort::AmountVnd
            | CustomerReceiptSort::CreatedAt
            | CustomerReceiptSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CustomerReceiptFilter {
    pub q: Option<String>,
    pub status: Option<PaymentStatus>,
    pub customer_id: Option<Uuid>,
    pub method: Option<PaymentMethod>,
    pub has_unallocated: Option<bool>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<CustomerReceiptSort>>,
}

#[derive(Debug, Clone)]
pub struct NewCustomerReceipt {
    pub customer_id: Uuid,
    pub receipt_date: NaiveDate,
    pub method: PaymentMethod,
    pub reference_no: Option<String>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub amount: Decimal,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub allocations: Vec<NewAllocation>,
}

#[derive(Debug, Clone, Default)]
pub struct CustomerReceiptPatch {
    pub receipt_date: Option<NaiveDate>,
    pub method: Option<PaymentMethod>,
    pub reference_no: Option<Option<String>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl CustomerReceiptPatch {
    pub fn is_empty(&self) -> bool {
        self.receipt_date.is_none()
            && self.method.is_none()
            && self.reference_no.is_none()
            && self.currency.is_none()
            && self.exchange_rate.is_none()
            && self.amount.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiptAllocationRejection {
    InvoiceNotFound,
    Duplicate {
        invoice_number: String,
    },
    OtherCustomer {
        invoice_number: String,
    },
    NotDebt {
        invoice_number: String,
        kind: CustomerInvoiceKind,
    },
    NotPosted {
        invoice_number: String,
        status: CustomerInvoiceStatus,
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
pub enum ReceiptWrite<T> {
    Done(T),
    NotFound,
    WrongStatus(PaymentStatus),
    Stale,
    CustomerNotFound,
    ExchangeRateRequired,
    CurrencyLocked,
    AmountBelowAllocated {
        allocated: Decimal,
    },
    AllocationsExceedAmount {
        requested: Decimal,
        available: Decimal,
    },
    AllocationsRejected(Vec<(i32, ReceiptAllocationRejection)>),
    SelfApproval,
}

pub trait CustomerReceiptRepo: Send + Sync {
    fn list(
        &self,
        filter: &CustomerReceiptFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<CustomerReceiptRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<CustomerReceiptDetail>, RepoError>> + Send;

    fn create(
        &self,
        receipt: NewCustomerReceipt,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: CustomerReceiptPatch,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<()>, RepoError>> + Send;

    fn replace_allocations(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewAllocation>,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>> + Send;

    fn add_allocations(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewAllocation>,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>> + Send;

    fn submit(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>> + Send;

    fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>> + Send;

    fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>> + Send;
}
