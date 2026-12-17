use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        vendor_invoice::InvoiceStatus,
        vendor_payment::{
            InvoicePayment, PaymentMethod, PaymentStatus, VendorPaymentDetail, VendorPaymentRecord,
        },
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const CHK_VENDOR_PAYMENTS_VND_RATE: &str = "chk_vendor_payments_vnd_rate";
pub const CHK_VENDOR_PAYMENTS_APPROVER: &str = "chk_vendor_payments_approver";
pub const UQ_VENDOR_PAYMENTS_PAYMENT_NUMBER: &str = "uq_vendor_payments_payment_number";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorPaymentSort {
    PaymentNumber,
    PaymentDate,
    Amount,
    AmountVnd,
    Status,
    VendorCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for VendorPaymentSort {
    fn default_order(self) -> SortOrder {
        match self {
            VendorPaymentSort::Status | VendorPaymentSort::VendorCode => SortOrder::Asc,
            VendorPaymentSort::PaymentNumber
            | VendorPaymentSort::PaymentDate
            | VendorPaymentSort::Amount
            | VendorPaymentSort::AmountVnd
            | VendorPaymentSort::CreatedAt
            | VendorPaymentSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct VendorPaymentFilter {
    pub q: Option<String>,
    pub status: Option<PaymentStatus>,
    pub vendor_id: Option<Uuid>,
    pub method: Option<PaymentMethod>,
    pub has_unallocated: Option<bool>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<VendorPaymentSort>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewAllocation {
    pub invoice_id: Uuid,
    pub amount: Decimal,
}

#[derive(Debug, Clone)]
pub struct NewVendorPayment {
    pub vendor_id: Uuid,
    pub payment_date: NaiveDate,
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
pub struct VendorPaymentPatch {
    pub payment_date: Option<NaiveDate>,
    pub method: Option<PaymentMethod>,
    pub reference_no: Option<Option<String>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl VendorPaymentPatch {
    pub fn is_empty(&self) -> bool {
        self.payment_date.is_none()
            && self.method.is_none()
            && self.reference_no.is_none()
            && self.currency.is_none()
            && self.exchange_rate.is_none()
            && self.amount.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllocationRejection {
    InvoiceNotFound,
    Duplicate {
        invoice_number: String,
    },
    NotPosted {
        invoice_number: String,
        status: InvoiceStatus,
    },
    OtherVendor {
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
pub enum PaymentWrite<T> {
    Done(T),
    NotFound,
    WrongStatus(PaymentStatus),
    Stale,
    VendorNotFound,
    ExchangeRateRequired,
    CurrencyLocked,
    AmountBelowAllocated {
        allocated: Decimal,
    },
    AllocationsExceedAmount {
        requested: Decimal,
        available: Decimal,
    },
    AllocationsRejected(Vec<(i32, AllocationRejection)>),
    SelfApproval,
}

pub trait VendorPaymentRepo: Send + Sync {
    fn list(
        &self,
        filter: &VendorPaymentFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<VendorPaymentRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<VendorPaymentDetail>, RepoError>> + Send;

    fn for_invoice(
        &self,
        invoice_id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<InvoicePayment>>, RepoError>> + Send;

    fn create(
        &self,
        payment: NewVendorPayment,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<VendorPaymentDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: VendorPaymentPatch,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<VendorPaymentDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<()>, RepoError>> + Send;

    fn replace_allocations(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewAllocation>,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<VendorPaymentDetail>, RepoError>> + Send;

    fn add_allocations(
        &self,
        id: Uuid,
        revision: i32,
        allocations: Vec<NewAllocation>,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<VendorPaymentDetail>, RepoError>> + Send;

    fn submit(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<VendorPaymentDetail>, RepoError>> + Send;

    fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<VendorPaymentDetail>, RepoError>> + Send;

    fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<VendorPaymentDetail>, RepoError>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<PaymentWrite<VendorPaymentDetail>, RepoError>> + Send;
}
