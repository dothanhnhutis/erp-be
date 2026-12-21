use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        customer::CustomerRef,
        purchase_order::UserRef,
        vendor_payment::{PaymentMethod, PaymentStatus},
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CustomerInvoiceKind {
    Invoice,
    CreditNote,
    Opening,
}

impl CustomerInvoiceKind {
    pub const ALL: [CustomerInvoiceKind; 3] = [
        CustomerInvoiceKind::Invoice,
        CustomerInvoiceKind::CreditNote,
        CustomerInvoiceKind::Opening,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CustomerInvoiceKind::Invoice => "INVOICE",
            CustomerInvoiceKind::CreditNote => "CREDIT_NOTE",
            CustomerInvoiceKind::Opening => "OPENING",
        }
    }

    pub fn is_debt(self) -> bool {
        matches!(
            self,
            CustomerInvoiceKind::Invoice | CustomerInvoiceKind::Opening
        )
    }
}

impl std::str::FromStr for CustomerInvoiceKind {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        CustomerInvoiceKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| DomainError::InvalidDocType(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CustomerInvoiceStatus {
    Draft,
    Posted,
    Cancelled,
}

impl CustomerInvoiceStatus {
    pub const ALL: [CustomerInvoiceStatus; 3] = [
        CustomerInvoiceStatus::Draft,
        CustomerInvoiceStatus::Posted,
        CustomerInvoiceStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CustomerInvoiceStatus::Draft => "DRAFT",
            CustomerInvoiceStatus::Posted => "POSTED",
            CustomerInvoiceStatus::Cancelled => "CANCELLED",
        }
    }
}

impl std::str::FromStr for CustomerInvoiceStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        CustomerInvoiceStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidInvoiceStatus(s.to_owned()))
    }
}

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
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn round_trips_through_db_strings_and_json() {
        for k in CustomerInvoiceKind::ALL {
            assert_eq!(CustomerInvoiceKind::from_str(k.as_str()).unwrap(), k);
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
        }
        for s in CustomerInvoiceStatus::ALL {
            assert_eq!(CustomerInvoiceStatus::from_str(s.as_str()).unwrap(), s);
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert!(CustomerInvoiceKind::from_str("X").is_err());
        assert!(CustomerInvoiceStatus::from_str("PENDING_APPROVAL").is_err());
        assert!(CustomerInvoiceKind::Opening.is_debt());
        assert!(!CustomerInvoiceKind::CreditNote.is_debt());
    }
}
