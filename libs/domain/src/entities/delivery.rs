use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        stock::{PartialDate, StockDocStatus},
        stock_issue::IssueType,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DeliveryStatus {
    Pending,
    Received,
    Problem,
}

impl DeliveryStatus {
    pub const ALL: [DeliveryStatus; 3] = [
        DeliveryStatus::Pending,
        DeliveryStatus::Received,
        DeliveryStatus::Problem,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryStatus::Pending => "PENDING",
            DeliveryStatus::Received => "RECEIVED",
            DeliveryStatus::Problem => "PROBLEM",
        }
    }
}

impl std::str::FromStr for DeliveryStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        DeliveryStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidDeliveryStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryBrief {
    pub status: DeliveryStatus,
    pub receiver_name: Option<String>,
    pub confirmed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryConfirmation {
    pub token: String,
    pub status: DeliveryStatus,
    pub receiver_name: Option<String>,
    pub receiver_phone: Option<String>,
    pub note: Option<String>,
    pub confirmed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryCustomer {
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    pub tax_code: Option<String>,
    pub phone: Option<String>,
    pub contact_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliverySalesOrder {
    pub id: Uuid,
    pub so_number: String,
    pub customer_po_no: Option<String>,
    pub currency: Currency,
    pub ship_contact: Option<String>,
    pub ship_phone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryNoteLine {
    pub line_no: i32,
    pub item_code: String,
    pub item_name: String,
    pub lot_code: String,
    pub market_lot_code: Option<String>,
    pub mfg_date: Option<PartialDate>,
    pub expiry_date: Option<PartialDate>,
    pub uom_code: String,
    pub uom_name: String,
    pub qty: Decimal,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
}

impl DeliveryNoteLine {
    pub fn amount(&self) -> Option<Decimal> {
        self.unit_price.map(|p| (self.qty * p).round_dp(2))
    }

    pub fn vat_amount(&self) -> Option<Decimal> {
        let pct = self.vat_rate_pct.unwrap_or(Decimal::ZERO);
        self.unit_price
            .map(|p| (self.qty * p * pct / Decimal::ONE_HUNDRED).round_dp(2))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryNote {
    pub issue_id: Uuid,
    pub issue_number: String,
    pub issue_type: IssueType,
    pub status: StockDocStatus,
    pub issued_at: DateTime<Utc>,
    pub customer: Option<DeliveryCustomer>,
    pub counterparty: Option<String>,
    pub ship_address: Option<String>,
    pub notes: Option<String>,
    pub sales_order: Option<DeliverySalesOrder>,
    pub warehouses: Vec<String>,
    pub created_by: String,
    pub lines: Vec<DeliveryNoteLine>,
    pub confirmation: Option<DeliveryConfirmation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryTotals {
    pub qty: Decimal,
    pub amount: Decimal,
    pub vat_amount: Decimal,
}

impl DeliveryNote {
    pub fn receiver(&self) -> Option<&str> {
        self.customer
            .as_ref()
            .map(|c| c.name.as_str())
            .or(self.counterparty.as_deref())
    }

    pub fn totals(&self) -> DeliveryTotals {
        self.lines.iter().fold(
            DeliveryTotals {
                qty: Decimal::ZERO,
                amount: Decimal::ZERO,
                vat_amount: Decimal::ZERO,
            },
            |t, l| DeliveryTotals {
                qty: t.qty + l.qty,
                amount: t.amount + l.amount().unwrap_or(Decimal::ZERO),
                vat_amount: t.vat_amount + l.vat_amount().unwrap_or(Decimal::ZERO),
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryReceipt {
    pub status: DeliveryStatus,
    pub receiver_name: String,
    pub receiver_phone: Option<String>,
    pub note: Option<String>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmOutcome {
    Done(Box<DeliveryNote>),
    NotFound,
    AlreadyConfirmed,
    Cancelled,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn line(qty: &str, price: Option<&str>, vat: Option<&str>) -> DeliveryNoteLine {
        DeliveryNoteLine {
            line_no: 1,
            item_code: "SP".into(),
            item_name: "Sản phẩm".into(),
            lot_code: "L1".into(),
            market_lot_code: None,
            mfg_date: None,
            expiry_date: None,
            uom_code: "PCS".into(),
            uom_name: "Cái".into(),
            qty: d(qty),
            unit_price: price.map(d),
            vat_rate_pct: vat.map(d),
        }
    }

    #[test]
    fn status_round_trips() {
        for s in DeliveryStatus::ALL {
            assert_eq!(DeliveryStatus::from_str(s.as_str()).unwrap(), s);
        }
        assert!(DeliveryStatus::from_str("X").is_err());
    }

    #[test]
    fn line_amounts_and_totals() {
        let a = line("3", Some("12500.5"), Some("8"));
        assert_eq!(a.amount(), Some(d("37501.50")));
        assert_eq!(a.vat_amount(), Some(d("3000.12")));
        let free = line("2", None, None);
        assert_eq!(free.amount(), None);
        let note = DeliveryNote {
            issue_id: Uuid::nil(),
            issue_number: "GI-1".into(),
            issue_type: IssueType::Sale,
            status: StockDocStatus::Posted,
            issued_at: Utc::now(),
            customer: None,
            counterparty: Some("Khách lẻ".into()),
            ship_address: None,
            notes: None,
            sales_order: None,
            warehouses: Vec::new(),
            created_by: "u".into(),
            lines: vec![a, free],
            confirmation: None,
        };
        let t = note.totals();
        assert_eq!(t.qty, d("5"));
        assert_eq!(t.amount, d("37501.50"));
        assert_eq!(t.vat_amount, d("3000.12"));
        assert_eq!(note.receiver(), Some("Khách lẻ"));
    }
}
