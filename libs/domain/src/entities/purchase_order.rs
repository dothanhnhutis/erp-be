use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use crate::entities::currency::Currency;
use crate::{
    entities::{
        document_event::DocumentEventRecord, item::ItemRef, stock::StockDocStatus,
        vendor::VendorRef,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PoStatus {
    Draft,
    Confirmed,
    PartiallyReceived,
    Received,
    Closed,
    Cancelled,
}

impl PoStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PoStatus::Draft => "DRAFT",
            PoStatus::Confirmed => "CONFIRMED",
            PoStatus::PartiallyReceived => "PARTIALLY_RECEIVED",
            PoStatus::Received => "RECEIVED",
            PoStatus::Closed => "CLOSED",
            PoStatus::Cancelled => "CANCELLED",
        }
    }

    pub fn is_open(self) -> bool {
        matches!(self, PoStatus::Confirmed | PoStatus::PartiallyReceived)
    }
}

impl std::str::FromStr for PoStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "DRAFT" => Ok(PoStatus::Draft),
            "CONFIRMED" => Ok(PoStatus::Confirmed),
            "PARTIALLY_RECEIVED" => Ok(PoStatus::PartiallyReceived),
            "RECEIVED" => Ok(PoStatus::Received),
            "CLOSED" => Ok(PoStatus::Closed),
            "CANCELLED" => Ok(PoStatus::Cancelled),
            other => Err(DomainError::InvalidPoStatus(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRef {
    pub id: Uuid,
    pub username: Option<String>,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseOrderRecord {
    pub id: Uuid,
    pub po_number: String,
    pub vendor: VendorRef,
    pub status: PoStatus,
    pub order_date: NaiveDate,
    pub expected_delivery_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub subtotal: Decimal,
    pub shipping_fee: Decimal,
    pub tax_amount: Decimal,
    pub discount_amount: Decimal,
    pub total_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub notes: Option<String>,
    pub created_by: UserRef,
    pub confirmed_by: Option<UserRef>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub closed_by: Option<UserRef>,
    pub closed_at: Option<DateTime<Utc>>,
    pub close_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseOrderLineRecord {
    pub id: Uuid,
    pub po_id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub vendor_item_code: Option<String>,
    pub vendor_item_name: Option<String>,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    pub unit_price: Decimal,
    pub unit_price_base: Decimal,
    pub vat_rate_pct: Decimal,
    pub line_amount: Decimal,
    pub line_vat_amount: Decimal,
    pub line_amount_with_vat: Decimal,
    pub received_qty: Decimal,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoReceiptRef {
    pub id: Uuid,
    pub gr_number: String,
    pub status: StockDocStatus,
    pub received_at: DateTime<Utc>,
    pub posted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseOrderDetail {
    pub order: PurchaseOrderRecord,
    pub lines: Vec<PurchaseOrderLineRecord>,
    pub receipts: Vec<PoReceiptRef>,
    pub events: Vec<DocumentEventRecord>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn enums_round_trip_through_db_strings_and_json() {
        for s in [
            PoStatus::Draft,
            PoStatus::Confirmed,
            PoStatus::PartiallyReceived,
            PoStatus::Received,
            PoStatus::Closed,
            PoStatus::Cancelled,
        ] {
            assert_eq!(PoStatus::from_str(s.as_str()).unwrap(), s);
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert!(PoStatus::from_str("draft").is_err());
    }

    #[test]
    fn only_confirmed_and_partially_received_are_open() {
        assert!(!PoStatus::Draft.is_open());
        assert!(PoStatus::Confirmed.is_open());
        assert!(PoStatus::PartiallyReceived.is_open());
        assert!(!PoStatus::Received.is_open());
        assert!(!PoStatus::Closed.is_open());
        assert!(!PoStatus::Cancelled.is_open());
    }
}
