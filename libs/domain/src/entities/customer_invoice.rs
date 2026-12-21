use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency, customer::CustomerRef, item::ItemRef, payable::InvoiceSettlement,
        purchase_order::UserRef, sales_order::SalesOrderRef, vendor_payment::PaymentStatus,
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

    pub fn doc_type(self) -> &'static str {
        match self {
            CustomerInvoiceKind::Invoice => "SI",
            CustomerInvoiceKind::CreditNote => "CN",
            CustomerInvoiceKind::Opening => "AO",
        }
    }

    pub fn is_debt(self) -> bool {
        matches!(
            self,
            CustomerInvoiceKind::Invoice | CustomerInvoiceKind::Opening
        )
    }

    pub fn has_lines(self) -> bool {
        self != CustomerInvoiceKind::Opening
    }
}

impl std::str::FromStr for CustomerInvoiceKind {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        CustomerInvoiceKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| DomainError::InvalidCustomerInvoiceKind(s.to_owned()))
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
            .ok_or_else(|| DomainError::InvalidCustomerInvoiceStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CustomerInvoiceLineType {
    Goods,
    Other,
}

impl CustomerInvoiceLineType {
    pub fn as_str(self) -> &'static str {
        match self {
            CustomerInvoiceLineType::Goods => "GOODS",
            CustomerInvoiceLineType::Other => "OTHER",
        }
    }
}

impl std::str::FromStr for CustomerInvoiceLineType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "GOODS" => Ok(CustomerInvoiceLineType::Goods),
            "OTHER" => Ok(CustomerInvoiceLineType::Other),
            other => Err(DomainError::InvalidInvoiceLineType(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SettlementSourceKind {
    Receipt,
    CreditNote,
}

impl SettlementSourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SettlementSourceKind::Receipt => "RECEIPT",
            SettlementSourceKind::CreditNote => "CREDIT_NOTE",
        }
    }
}

impl std::str::FromStr for SettlementSourceKind {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "RECEIPT" => Ok(SettlementSourceKind::Receipt),
            "CREDIT_NOTE" => Ok(SettlementSourceKind::CreditNote),
            other => Err(DomainError::InvalidSettlementSource(other.to_owned())),
        }
    }
}

pub fn invoice_qty(qty_base: Decimal, conversion_factor: Decimal) -> Decimal {
    if conversion_factor <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    (qty_base / conversion_factor)
        .trunc_with_scale(3)
        .max(Decimal::ZERO)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerInvoiceRef {
    pub id: Uuid,
    pub invoice_number: String,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerInvoiceRecord {
    pub id: Uuid,
    pub invoice_number: String,
    pub kind: CustomerInvoiceKind,
    pub customer: CustomerRef,
    pub original_invoice: Option<CustomerInvoiceRef>,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub subtotal: Decimal,
    pub tax_amount: Decimal,
    pub total_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub settlement: Option<InvoiceSettlement>,
    pub applied_amount: Option<Decimal>,
    pub status: CustomerInvoiceStatus,
    pub notes: Option<String>,
    pub revision: i32,
    pub line_count: u64,
    pub issue_numbers: Vec<String>,
    pub so_numbers: Vec<String>,
    pub return_numbers: Vec<String>,
    pub created_by: UserRef,
    pub posted_by: Option<UserRef>,
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl CustomerInvoiceRecord {
    pub fn unapplied_amount(&self) -> Option<Decimal> {
        self.applied_amount.map(|a| self.total_amount - a)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceIssueLineRef {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub issue_number: String,
    pub line_no: i32,
    pub lot_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceReturnLineRef {
    pub id: Uuid,
    pub return_id: Uuid,
    pub return_number: String,
    pub line_no: i32,
    pub lot_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerInvoiceLineRecord {
    pub id: Uuid,
    pub line_no: i32,
    pub line_type: CustomerInvoiceLineType,
    pub issue_line: Option<InvoiceIssueLineRef>,
    pub return_line: Option<InvoiceReturnLineRef>,
    pub sales_order: Option<SalesOrderRef>,
    pub item: Option<ItemRef>,
    pub uom_code: Option<String>,
    pub uom_name: Option<String>,
    pub conversion_factor: Option<Decimal>,
    pub description: Option<String>,
    pub qty: Decimal,
    pub qty_base: Option<Decimal>,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
    pub line_amount: Decimal,
    pub line_vat_amount: Decimal,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementTarget {
    pub id: Uuid,
    pub invoice_number: String,
    pub kind: CustomerInvoiceKind,
    pub series: Option<String>,
    pub number: Option<String>,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerSettlement {
    pub id: Uuid,
    pub amount: Decimal,
    pub source_kind: SettlementSourceKind,
    pub source_id: Uuid,
    pub source_number: String,
    pub source_date: NaiveDate,
    pub source_status: PaymentStatus,
    pub target: SettlementTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerInvoiceDetail {
    pub invoice: CustomerInvoiceRecord,
    pub lines: Vec<CustomerInvoiceLineRecord>,
    pub settlements: Vec<CustomerSettlement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceableLine {
    pub issue_line_id: Uuid,
    pub issue_id: Uuid,
    pub issue_number: String,
    pub issued_at: DateTime<Utc>,
    pub customer: CustomerRef,
    pub sales_order: Option<SalesOrderRef>,
    pub line_no: i32,
    pub item: ItemRef,
    pub lot_code: Option<String>,
    pub uom_code: String,
    pub issued_qty: Decimal,
    pub invoiced_qty: Decimal,
    pub remaining_qty: Decimal,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Decimal,
    pub currency: Currency,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditableLine {
    pub return_line_id: Uuid,
    pub return_id: Uuid,
    pub return_number: String,
    pub returned_at: DateTime<Utc>,
    pub line_no: i32,
    pub item: ItemRef,
    pub lot_code: Option<String>,
    pub uom_code: String,
    pub returned_qty: Decimal,
    pub credited_qty: Decimal,
    pub remaining_qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn enums_round_trip_through_db_strings_and_json() {
        for k in CustomerInvoiceKind::ALL {
            assert_eq!(CustomerInvoiceKind::from_str(k.as_str()).unwrap(), k);
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
        }
        for s in CustomerInvoiceStatus::ALL {
            assert_eq!(CustomerInvoiceStatus::from_str(s.as_str()).unwrap(), s);
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        for t in [
            CustomerInvoiceLineType::Goods,
            CustomerInvoiceLineType::Other,
        ] {
            assert_eq!(CustomerInvoiceLineType::from_str(t.as_str()).unwrap(), t);
        }
        for s in [
            SettlementSourceKind::Receipt,
            SettlementSourceKind::CreditNote,
        ] {
            assert_eq!(SettlementSourceKind::from_str(s.as_str()).unwrap(), s);
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert!(CustomerInvoiceKind::from_str("DEBIT_NOTE").is_err());
        assert!(CustomerInvoiceStatus::from_str("PENDING_APPROVAL").is_err());
        assert!(CustomerInvoiceLineType::from_str("FREIGHT").is_err());
    }

    #[test]
    fn kinds_know_their_prefix_and_role() {
        assert_eq!(CustomerInvoiceKind::Invoice.doc_type(), "SI");
        assert_eq!(CustomerInvoiceKind::CreditNote.doc_type(), "CN");
        assert_eq!(CustomerInvoiceKind::Opening.doc_type(), "AO");
        assert!(CustomerInvoiceKind::Invoice.is_debt());
        assert!(CustomerInvoiceKind::Opening.is_debt());
        assert!(!CustomerInvoiceKind::CreditNote.is_debt());
        assert!(!CustomerInvoiceKind::Opening.has_lines());
    }

    #[test]
    fn invoice_qty_never_rounds_up() {
        assert_eq!(invoice_qty(d("10"), d("1")), d("10"));
        assert_eq!(invoice_qty(d("1"), d("3")), d("0.333"));
        assert_eq!(invoice_qty(d("24"), d("12")), d("2"));
        assert_eq!(invoice_qty(d("-1"), d("1")), d("0"));
        assert_eq!(invoice_qty(d("5"), d("0")), d("0"));
    }
}
