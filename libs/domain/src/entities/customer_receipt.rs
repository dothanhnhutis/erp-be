use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::entities::{
    currency::Currency,
    customer::CustomerRef,
    customer_invoice::CustomerInvoiceKind,
    document_event::DocumentEventRecord,
    purchase_order::UserRef,
    vendor_payment::{PaymentMethod, PaymentStatus},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerReceiptRecord {
    pub id: Uuid,
    pub receipt_number: String,
    pub customer: CustomerRef,
    pub receipt_date: NaiveDate,
    pub method: PaymentMethod,
    pub reference_no: Option<String>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub amount: Decimal,
    pub allocated_amount: Decimal,
    pub amount_vnd: Decimal,
    pub notes: Option<String>,
    pub status: PaymentStatus,
    pub revision: i32,
    pub created_by: UserRef,
    pub submitted_by: Option<UserRef>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub approved_by: Option<UserRef>,
    pub approved_at: Option<DateTime<Utc>>,
    pub rejected_by: Option<UserRef>,
    pub rejected_at: Option<DateTime<Utc>>,
    pub reject_reason: Option<String>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl CustomerReceiptRecord {
    pub fn unallocated_amount(&self) -> Decimal {
        self.amount - self.allocated_amount
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptInvoiceRef {
    pub id: Uuid,
    pub invoice_number: String,
    pub kind: CustomerInvoiceKind,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptAllocation {
    pub id: Uuid,
    pub invoice: ReceiptInvoiceRef,
    pub amount: Decimal,
    pub invoice_total: Decimal,
    pub invoice_outstanding: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerReceiptDetail {
    pub receipt: CustomerReceiptRecord,
    pub allocations: Vec<ReceiptAllocation>,
    pub events: Vec<DocumentEventRecord>,
}
