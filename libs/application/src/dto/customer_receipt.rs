use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        customer_invoice::CustomerInvoiceKind,
        customer_receipt::{
            CustomerReceiptDetail, CustomerReceiptRecord, ReceiptAllocation, ReceiptInvoiceRef,
        },
        receivable::{
            CustomerReceivable, CustomerStatement, ReceivableInvoice, StatementCustomer,
            StatementDocKind, StatementEntry,
        },
        vendor_payment::{PaymentMethod, PaymentStatus},
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        customer_receipt::{CustomerReceiptFilter, CustomerReceiptSort},
        receivable::{ReceivableInvoiceFilter, ReceivableInvoiceSort},
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use shared::config::CompanyConfig;
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    document_event::DocumentEventResponse,
    pagination::{
        SortParam, normalize_search, page_request, serialize_opt_dt_to_3millis, sort_keys,
    },
    purchasing::UserRefResponse,
    sales::CustomerRefResponse,
    vendor_payment::{AllocationRequest, PayableAmountsResponse, PayableTotalResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct CustomerReceiptListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<PaymentStatus>,
    pub customer_id: Option<Uuid>,
    pub method: Option<PaymentMethod>,
    pub has_unallocated: Option<bool>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Option<SortParam<CustomerReceiptSort>>,
}

impl CustomerReceiptListQuery {
    pub fn into_filter(self) -> (CustomerReceiptFilter, PageRequest) {
        let newest = SortKey::new(CustomerReceiptSort::ReceiptDate, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                CustomerReceiptSort::ReceiptNumber,
                SortOrder::Desc,
            ));
        }
        (
            CustomerReceiptFilter {
                q: normalize_search(self.q),
                status: self.status,
                customer_id: self.customer_id,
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

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateCustomerReceiptRequest {
    pub customer_id: Uuid,
    pub receipt_date: NaiveDate,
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
pub struct UpdateCustomerReceiptRequest {
    pub revision: i32,
    pub receipt_date: Option<NaiveDate>,
    pub method: Option<PaymentMethod>,
    #[validate(length(max = 100, message = "Số tham chiếu tối đa 100 ký tự"))]
    pub reference_no: Option<String>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub amount: Option<Decimal>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CustomerReceiptResponse {
    pub id: Uuid,
    pub receipt_number: String,
    pub customer: CustomerRefResponse,
    pub receipt_date: NaiveDate,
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

impl From<CustomerReceiptRecord> for CustomerReceiptResponse {
    fn from(r: CustomerReceiptRecord) -> Self {
        let unallocated_amount = r.unallocated_amount().normalize();
        Self {
            id: r.id,
            receipt_number: r.receipt_number,
            customer: r.customer.into(),
            receipt_date: r.receipt_date,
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
pub struct ReceiptInvoiceResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub kind: CustomerInvoiceKind,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
}

impl From<ReceiptInvoiceRef> for ReceiptInvoiceResponse {
    fn from(i: ReceiptInvoiceRef) -> Self {
        Self {
            id: i.id,
            invoice_number: i.invoice_number,
            kind: i.kind,
            series: i.series,
            number: i.number,
            invoice_date: i.invoice_date,
            due_date: i.due_date,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ReceiptAllocationResponse {
    pub id: Uuid,
    pub invoice: ReceiptInvoiceResponse,
    pub amount: Decimal,
    pub invoice_total: Decimal,
    pub invoice_outstanding: Decimal,
}

impl From<ReceiptAllocation> for ReceiptAllocationResponse {
    fn from(a: ReceiptAllocation) -> Self {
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
pub struct CustomerReceiptDetailResponse {
    #[serde(flatten)]
    pub receipt: CustomerReceiptResponse,
    pub allocations: Vec<ReceiptAllocationResponse>,
    pub events: Vec<DocumentEventResponse>,
}

impl From<CustomerReceiptDetail> for CustomerReceiptDetailResponse {
    fn from(d: CustomerReceiptDetail) -> Self {
        Self {
            receipt: d.receipt.into(),
            allocations: d.allocations.into_iter().map(Into::into).collect(),
            events: d.events.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct ReceivableSummaryQuery {
    pub as_of: Option<NaiveDate>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub customer_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct ReceivableInvoiceQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub as_of: Option<NaiveDate>,
    pub customer_id: Option<Uuid>,
    pub kind: Option<CustomerInvoiceKind>,
    pub currency: Option<Currency>,
    pub overdue: Option<bool>,
    pub due_to: Option<NaiveDate>,
    pub sort: Option<SortParam<ReceivableInvoiceSort>>,
}

impl ReceivableInvoiceQuery {
    pub fn into_filter(self, today: NaiveDate) -> (ReceivableInvoiceFilter, PageRequest) {
        let oldest = SortKey::new(ReceivableInvoiceSort::DueDate, SortOrder::Asc);
        let mut sort = sort_keys(self.sort, oldest);
        if sort == [oldest] {
            sort.push(SortKey::new(
                ReceivableInvoiceSort::InvoiceDate,
                SortOrder::Asc,
            ));
        }
        (
            ReceivableInvoiceFilter {
                as_of: self.as_of.unwrap_or(today),
                q: normalize_search(self.q),
                customer_id: self.customer_id,
                kind: self.kind,
                currency: self.currency,
                overdue: self.overdue,
                due_to: self.due_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Serialize)]
pub struct CustomerReceivableResponse {
    pub customer: CustomerRefResponse,
    pub currency: Currency,
    #[serde(flatten)]
    pub amounts: PayableAmountsResponse,
}

impl From<CustomerReceivable> for CustomerReceivableResponse {
    fn from(r: CustomerReceivable) -> Self {
        Self {
            customer: r.customer.into(),
            currency: r.currency,
            amounts: r.amounts.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ReceivableSummaryResponse {
    pub as_of: NaiveDate,
    pub items: Vec<CustomerReceivableResponse>,
    pub totals: Vec<PayableTotalResponse>,
}

#[derive(Debug, Serialize)]
pub struct ReceivableInvoiceResponse {
    pub id: Uuid,
    pub invoice_number: String,
    pub kind: CustomerInvoiceKind,
    pub series: Option<String>,
    pub number: Option<String>,
    pub customer: CustomerRefResponse,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub total_amount: Decimal,
    pub paid_amount: Decimal,
    pub outstanding_amount: Decimal,
    pub days_overdue: Option<i64>,
}

impl From<ReceivableInvoice> for ReceivableInvoiceResponse {
    fn from(i: ReceivableInvoice) -> Self {
        Self {
            id: i.id,
            invoice_number: i.invoice_number,
            kind: i.kind,
            series: i.series,
            number: i.number,
            customer: i.customer.into(),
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

#[derive(Debug, Deserialize, Validate)]
pub struct CustomerStatementQuery {
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub currency: Option<Currency>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompanyResponse {
    pub name: String,
    pub address: String,
    pub tax_code: String,
    pub phone: String,
}

impl From<&CompanyConfig> for CompanyResponse {
    fn from(c: &CompanyConfig) -> Self {
        Self {
            name: c.name.clone(),
            address: c.address.clone(),
            tax_code: c.tax_code.clone(),
            phone: c.phone.clone(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StatementCustomerResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    pub tax_code: Option<String>,
    pub phone: Option<String>,
    pub contact_name: Option<String>,
}

impl From<StatementCustomer> for StatementCustomerResponse {
    fn from(c: StatementCustomer) -> Self {
        Self {
            id: c.id,
            code: c.code,
            name: c.name,
            address: c.address,
            tax_code: c.tax_code,
            phone: c.phone,
            contact_name: c.contact_name,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StatementEntryResponse {
    pub date: NaiveDate,
    pub doc_kind: StatementDocKind,
    pub doc_id: Uuid,
    pub doc_number: String,
    pub reference: Option<String>,
    pub description: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub balance: Decimal,
}

impl From<StatementEntry> for StatementEntryResponse {
    fn from(e: StatementEntry) -> Self {
        Self {
            date: e.date,
            doc_kind: e.doc_kind,
            doc_id: e.doc_id,
            doc_number: e.doc_number,
            reference: e.reference,
            description: e.description,
            debit: e.debit.normalize(),
            credit: e.credit.normalize(),
            balance: e.balance.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CustomerStatementResponse {
    pub company: CompanyResponse,
    pub customer: StatementCustomerResponse,
    pub currency: Currency,
    pub currencies: Vec<Currency>,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub opening_balance: Decimal,
    pub entries: Vec<StatementEntryResponse>,
    pub total_debit: Decimal,
    pub total_credit: Decimal,
    pub closing_balance: Decimal,
}

impl CustomerStatementResponse {
    pub fn new(company: CompanyResponse, s: CustomerStatement) -> Self {
        Self {
            company,
            customer: s.customer.into(),
            currency: s.currency,
            currencies: s.currencies,
            from: s.from,
            to: s.to,
            opening_balance: s.opening_balance.normalize(),
            entries: s.entries.into_iter().map(Into::into).collect(),
            total_debit: s.total_debit.normalize(),
            total_credit: s.total_credit.normalize(),
            closing_balance: s.closing_balance.normalize(),
        }
    }
}
