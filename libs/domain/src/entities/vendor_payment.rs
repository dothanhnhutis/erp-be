use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency, document_event::DocumentEventRecord, purchase_order::UserRef,
        vendor::VendorRef,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PaymentStatus {
    Draft,
    PendingApproval,
    Posted,
    Cancelled,
}

impl PaymentStatus {
    pub const ALL: [PaymentStatus; 4] = [
        PaymentStatus::Draft,
        PaymentStatus::PendingApproval,
        PaymentStatus::Posted,
        PaymentStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PaymentStatus::Draft => "DRAFT",
            PaymentStatus::PendingApproval => "PENDING_APPROVAL",
            PaymentStatus::Posted => "POSTED",
            PaymentStatus::Cancelled => "CANCELLED",
        }
    }
}

impl std::str::FromStr for PaymentStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        PaymentStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidPaymentStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PaymentMethod {
    Cash,
    BankTransfer,
}

impl PaymentMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            PaymentMethod::Cash => "CASH",
            PaymentMethod::BankTransfer => "BANK_TRANSFER",
        }
    }
}

impl std::str::FromStr for PaymentMethod {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "CASH" => Ok(PaymentMethod::Cash),
            "BANK_TRANSFER" => Ok(PaymentMethod::BankTransfer),
            other => Err(DomainError::InvalidPaymentMethod(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorPaymentRecord {
    pub id: Uuid,
    pub payment_number: String,
    pub vendor: VendorRef,
    pub payment_date: NaiveDate,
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

impl VendorPaymentRecord {
    pub fn unallocated_amount(&self) -> Decimal {
        self.amount - self.allocated_amount
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentInvoiceRef {
    pub id: Uuid,
    pub invoice_number: String,
    pub number: String,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentAllocation {
    pub id: Uuid,
    pub invoice: PaymentInvoiceRef,
    pub amount: Decimal,
    pub invoice_total: Decimal,
    pub invoice_outstanding: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorPaymentDetail {
    pub payment: VendorPaymentRecord,
    pub allocations: Vec<PaymentAllocation>,
    pub events: Vec<DocumentEventRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoicePayment {
    pub payment_id: Uuid,
    pub payment_number: String,
    pub payment_date: NaiveDate,
    pub method: PaymentMethod,
    pub status: PaymentStatus,
    pub amount: Decimal,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn round_trips_through_db_strings_and_json() {
        for s in PaymentStatus::ALL {
            assert_eq!(PaymentStatus::from_str(s.as_str()).unwrap(), s);
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        for m in [PaymentMethod::Cash, PaymentMethod::BankTransfer] {
            assert_eq!(PaymentMethod::from_str(m.as_str()).unwrap(), m);
            assert_eq!(serde_json::to_value(m).unwrap(), m.as_str());
        }
        assert!(PaymentStatus::from_str("X").is_err());
        assert!(PaymentMethod::from_str("X").is_err());
    }
}
