use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        payable::{PayableAmounts, PayableInvoice, VendorPayable},
        vendor_payment::{
            InvoicePayment, PaymentAllocation, PaymentInvoiceRef, PaymentMethod, PaymentStatus,
            VendorPaymentDetail, VendorPaymentRecord,
        },
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        payable::{PayableInvoiceFilter, PayableInvoiceSort},
        vendor_payment::{VendorPaymentFilter, VendorPaymentSort},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    document_event::DocumentEventResponse,
    pagination::{
        SortParam, normalize_search, page_request, serialize_opt_dt_to_3millis, sort_keys,
    },
    purchasing::{UserRefResponse, VendorRefResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct VendorPaymentListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<PaymentStatus>,
    pub vendor_id: Option<Uuid>,
    pub method: Option<PaymentMethod>,
    pub has_unallocated: Option<bool>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Option<SortParam<VendorPaymentSort>>,
}

impl VendorPaymentListQuery {
    pub fn into_filter(self) -> (VendorPaymentFilter, PageRequest) {
        let newest = SortKey::new(VendorPaymentSort::PaymentDate, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                VendorPaymentSort::PaymentNumber,
                SortOrder::Desc,
            ));
        }
        (
            VendorPaymentFilter {
                q: normalize_search(self.q),
                status: self.status,
                vendor_id: self.vendor_id,
                method: self.method,
                has_unallocated: self.has_unallocated,
                date_from: self.date_from,
                date_to: self.date_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllocationRequest {
    pub invoice_id: Uuid,
    pub amount: Decimal,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateVendorPaymentRequest {
    pub vendor_id: Uuid,
    pub payment_date: NaiveDate,
    pub method: PaymentMethod,
    #[validate(length(max = 100, message = "Số tham chiếu tối đa 100 ký tự"))]
    pub reference_no: Option<String>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Decimal,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    pub allocations: Vec<AllocationRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateVendorPaymentRequest {
    pub revision: i32,
    pub payment_date: Option<NaiveDate>,
    pub method: Option<PaymentMethod>,
    #[validate(length(max = 100, message = "Số tham chiếu tối đa 100 ký tự"))]
    pub reference_no: Option<String>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Option<Decimal>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AllocationsRequest {
    pub revision: i32,
    pub allocations: Vec<AllocationRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PaymentRevisionRequest {
    pub revision: i32,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PaymentReasonRequest {
    #[validate(length(max = 500, message = "Lý do tối đa 500 ký tự"))]
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct VendorPaymentResponse {
    pub id: Uuid,
    pub payment_number: String,
    pub vendor: VendorRefResponse,
    pub payment_date: NaiveDate,
    pub method: PaymentMethod,
    pub reference_no: Option<String>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub amount: Decimal,
    pub allocated_amount: Decimal,
    pub unallocated_amount: Decimal,
    pub amount_vnd: Decimal,
    pub notes: Option<String>,
    pub status: PaymentStatus,
    pub revision: i32,
    pub created_by: UserRefResponse,
    pub submitted_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub submitted_at: Option<DateTime<Utc>>,
    pub approved_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub approved_at: Option<DateTime<Utc>>,
    pub rejected_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub rejected_at: Option<DateTime<Utc>>,
    pub reject_reason: Option<String>,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<VendorPaymentRecord> for VendorPaymentResponse {
    fn from(r: VendorPaymentRecord) -> Self {
        let unallocated_amount = r.unallocated_amount().normalize();
        Self {
            id: r.id,
            payment_number: r.payment_number,
            vendor: r.vendor.into(),
            payment_date: r.payment_date,
            method: r.method,
            reference_no: r.reference_no,
            currency: r.currency,
            exchange_rate: r.exchange_rate.normalize(),
            amount: r.amount.normalize(),
            allocated_amount: r.allocated_amount.normalize(),
            unallocated_amount,
            amount_vnd: r.amount_vnd.normalize(),
            notes: r.notes,
            status: r.status,
            revision: r.revision,
            created_by: r.created_by.into(),
            submitted_by: r.submitted_by.map(Into::into),
            submitted_at: r.submitted_at,
            approved_by: r.approved_by.map(Into::into),
            approved_at: r.approved_at,
            rejected_by: r.rejected_by.map(Into::into),
            rejected_at: r.rejected_at,
            reject_reason: r.reject_reason,
            cancelled_by: r.cancelled_by.map(Into::into),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PaymentInvoiceResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub number: String,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
}

impl From<PaymentInvoiceRef> for PaymentInvoiceResponse {
    fn from(i: PaymentInvoiceRef) -> Self {
        Self {
            id: i.id,
            invoice_number: i.invoice_number,
            number: i.number,
            invoice_date: i.invoice_date,
            due_date: i.due_date,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PaymentAllocationResponse {
    pub id: Uuid,
    pub invoice: PaymentInvoiceResponse,
    pub amount: Decimal,
    pub invoice_total: Decimal,
    pub invoice_outstanding: Decimal,
}

impl From<PaymentAllocation> for PaymentAllocationResponse {
    fn from(a: PaymentAllocation) -> Self {
        Self {
            id: a.id,
            invoice: a.invoice.into(),
            amount: a.amount.normalize(),
            invoice_total: a.invoice_total.normalize(),
            invoice_outstanding: a.invoice_outstanding.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct VendorPaymentDetailResponse {
    #[serde(flatten)]
    pub payment: VendorPaymentResponse,
    pub allocations: Vec<PaymentAllocationResponse>,
    pub events: Vec<DocumentEventResponse>,
}

impl From<VendorPaymentDetail> for VendorPaymentDetailResponse {
    fn from(d: VendorPaymentDetail) -> Self {
        Self {
            payment: d.payment.into(),
            allocations: d.allocations.into_iter().map(Into::into).collect(),
            events: d.events.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct InvoicePaymentResponse {
    pub payment_id: Uuid,
    pub payment_number: String,
    pub payment_date: NaiveDate,
    pub method: PaymentMethod,
    pub status: PaymentStatus,
    pub amount: Decimal,
}

impl From<InvoicePayment> for InvoicePaymentResponse {
    fn from(p: InvoicePayment) -> Self {
        Self {
            payment_id: p.payment_id,
            payment_number: p.payment_number,
            payment_date: p.payment_date,
            method: p.method,
            status: p.status,
            amount: p.amount.normalize(),
        }
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct PayableSummaryQuery {
    pub as_of: Option<NaiveDate>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct PayableInvoiceQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub as_of: Option<NaiveDate>,
    pub vendor_id: Option<Uuid>,
    pub currency: Option<Currency>,
    pub overdue: Option<bool>,
    pub due_to: Option<NaiveDate>,
    pub sort: Option<SortParam<PayableInvoiceSort>>,
}

impl PayableInvoiceQuery {
    pub fn into_filter(self, today: NaiveDate) -> (PayableInvoiceFilter, PageRequest) {
        let oldest = SortKey::new(PayableInvoiceSort::DueDate, SortOrder::Asc);
        let mut sort = sort_keys(self.sort, oldest);
        if sort == [oldest] {
            sort.push(SortKey::new(
                PayableInvoiceSort::InvoiceDate,
                SortOrder::Asc,
            ));
        }
        (
            PayableInvoiceFilter {
                as_of: self.as_of.unwrap_or(today),
                q: normalize_search(self.q),
                vendor_id: self.vendor_id,
                currency: self.currency,
                overdue: self.overdue,
                due_to: self.due_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct PayableAmountsResponse {
    pub outstanding: Decimal,
    pub not_due: Decimal,
    pub overdue_1_30: Decimal,
    pub overdue_31_60: Decimal,
    pub overdue_61_90: Decimal,
    pub overdue_over_90: Decimal,
    pub no_due_date: Decimal,
    pub advance: Decimal,
    pub net: Decimal,
}

impl From<PayableAmounts> for PayableAmountsResponse {
    fn from(a: PayableAmounts) -> Self {
        Self {
            outstanding: a.outstanding.normalize(),
            not_due: a.not_due.normalize(),
            overdue_1_30: a.overdue_1_30.normalize(),
            overdue_31_60: a.overdue_31_60.normalize(),
            overdue_61_90: a.overdue_61_90.normalize(),
            overdue_over_90: a.overdue_over_90.normalize(),
            no_due_date: a.no_due_date.normalize(),
            advance: a.advance.normalize(),
            net: a.net().normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct VendorPayableResponse {
    pub vendor: VendorRefResponse,
    pub currency: Currency,
    #[serde(flatten)]
    pub amounts: PayableAmountsResponse,
}

impl From<VendorPayable> for VendorPayableResponse {
    fn from(p: VendorPayable) -> Self {
        Self {
            vendor: p.vendor.into(),
            currency: p.currency,
            amounts: p.amounts.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PayableTotalResponse {
    pub currency: Currency,
    #[serde(flatten)]
    pub amounts: PayableAmountsResponse,
}

#[derive(Debug, Serialize)]
pub struct PayableSummaryResponse {
    pub as_of: NaiveDate,
    pub items: Vec<VendorPayableResponse>,
    pub totals: Vec<PayableTotalResponse>,
}

#[derive(Debug, Serialize)]
pub struct PayableInvoiceResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub series: Option<String>,
    pub number: String,
    pub vendor: VendorRefResponse,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub total_amount: Decimal,
    pub paid_amount: Decimal,
    pub outstanding_amount: Decimal,
    pub days_overdue: Option<i64>,
}

impl From<PayableInvoice> for PayableInvoiceResponse {
    fn from(i: PayableInvoice) -> Self {
        Self {
            id: i.id,
            invoice_number: i.invoice_number,
            series: i.series,
            number: i.number,
            vendor: i.vendor.into(),
            invoice_date: i.invoice_date,
            due_date: i.due_date,
            currency: i.currency,
            exchange_rate: i.exchange_rate.normalize(),
            total_amount: i.total_amount.normalize(),
            paid_amount: i.paid_amount.normalize(),
            outstanding_amount: i.outstanding_amount.normalize(),
            days_overdue: i.days_overdue,
        }
    }
}
