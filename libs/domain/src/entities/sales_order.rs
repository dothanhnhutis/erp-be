use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency, customer::CustomerRef, document_event::DocumentEventRecord,
        item::ItemRef, purchase_order::UserRef, stock::StockDocStatus,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SoStatus {
    Draft,
    Confirmed,
    PartiallyDelivered,
    Delivered,
    Closed,
    Cancelled,
}

impl SoStatus {
    pub const ALL: [SoStatus; 6] = [
        SoStatus::Draft,
        SoStatus::Confirmed,
        SoStatus::PartiallyDelivered,
        SoStatus::Delivered,
        SoStatus::Closed,
        SoStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SoStatus::Draft => "DRAFT",
            SoStatus::Confirmed => "CONFIRMED",
            SoStatus::PartiallyDelivered => "PARTIALLY_DELIVERED",
            SoStatus::Delivered => "DELIVERED",
            SoStatus::Closed => "CLOSED",
            SoStatus::Cancelled => "CANCELLED",
        }
    }

    pub fn is_open(self) -> bool {
        matches!(self, SoStatus::Confirmed | SoStatus::PartiallyDelivered)
    }
}

impl std::str::FromStr for SoStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        SoStatus::ALL
            .into_iter()
            .find(|v| v.as_str() == s)
            .ok_or_else(|| DomainError::InvalidSoStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalesOrderRef {
    pub id: Uuid,
    pub so_number: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalesOrderRecord {
    pub id: Uuid,
    pub so_number: String,
    pub customer: CustomerRef,
    pub customer_po_no: Option<String>,
    pub status: SoStatus,
    pub order_date: NaiveDate,
    pub expected_delivery_date: Option<NaiveDate>,
    pub ship_address: Option<String>,
    pub ship_contact: Option<String>,
    pub ship_phone: Option<String>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub subtotal: Decimal,
    pub shipping_fee: Decimal,
    pub tax_amount: Decimal,
    pub discount_amount: Decimal,
    pub total_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub notes: Option<String>,
    pub revision: i32,
    pub line_count: u64,
    pub created_by: UserRef,
    pub confirmed_by: Option<UserRef>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub closed_by: Option<UserRef>,
    pub closed_at: Option<DateTime<Utc>>,
    pub close_reason: Option<String>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalesOrderLineRecord {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
    pub line_amount: Decimal,
    pub line_vat_amount: Decimal,
    pub line_amount_with_vat: Decimal,
    pub delivered_qty_base: Decimal,
    pub returned_qty_base: Decimal,
    pub notes: Option<String>,
}

impl SalesOrderLineRecord {
    pub fn remaining_qty_base(&self) -> Decimal {
        (self.ordered_qty_base - self.delivered_qty_base).max(Decimal::ZERO)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoIssueRef {
    pub id: Uuid,
    pub issue_number: String,
    pub status: StockDocStatus,
    pub issued_at: DateTime<Utc>,
    pub posted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalesOrderDetail {
    pub order: SalesOrderRecord,
    pub lines: Vec<SalesOrderLineRecord>,
    pub issues: Vec<SoIssueRef>,
    pub events: Vec<DocumentEventRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoLineDemand {
    pub line_id: Uuid,
    pub item_id: Uuid,
    pub remaining_qty_base: Decimal,
    pub item_available_qty_base: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoLineAvailability {
    pub line_id: Uuid,
    pub remaining_qty_base: Decimal,
    pub available_qty_base: Decimal,
    pub short_qty_base: Decimal,
}

pub fn allocate_availability(demands: &[SoLineDemand]) -> Vec<SoLineAvailability> {
    let mut left: std::collections::HashMap<Uuid, Decimal> = std::collections::HashMap::new();
    demands
        .iter()
        .map(|d| {
            let stock = left
                .entry(d.item_id)
                .or_insert(d.item_available_qty_base.max(Decimal::ZERO));
            let available = *stock;
            let short = (d.remaining_qty_base - available).max(Decimal::ZERO);
            *stock -= d.remaining_qty_base - short;
            SoLineAvailability {
                line_id: d.line_id,
                remaining_qty_base: d.remaining_qty_base.normalize(),
                available_qty_base: available.normalize(),
                short_qty_base: short.normalize(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn status_round_trips_and_only_two_are_open() {
        for s in SoStatus::ALL {
            assert_eq!(SoStatus::from_str(s.as_str()).unwrap(), s);
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert!(SoStatus::from_str("RECEIVED").is_err());
        let open: Vec<SoStatus> = SoStatus::ALL.into_iter().filter(|s| s.is_open()).collect();
        assert_eq!(open, [SoStatus::Confirmed, SoStatus::PartiallyDelivered]);
    }

    #[test]
    fn two_lines_of_one_item_do_not_count_the_same_stock_twice() {
        let (serum, cream) = (Uuid::now_v7(), Uuid::now_v7());
        let demand = |item_id, remaining: i64, stock: i64| SoLineDemand {
            line_id: Uuid::now_v7(),
            item_id,
            remaining_qty_base: Decimal::from(remaining),
            item_available_qty_base: Decimal::from(stock),
        };
        let out = allocate_availability(&[
            demand(serum, 60, 100),
            demand(cream, 5, 20),
            demand(serum, 60, 100),
            demand(serum, 0, 100),
        ]);
        let pairs: Vec<(i64, i64)> = out
            .iter()
            .map(|a| {
                (
                    a.available_qty_base.try_into().unwrap(),
                    a.short_qty_base.try_into().unwrap(),
                )
            })
            .collect();
        assert_eq!(pairs, [(100, 0), (20, 0), (40, 20), (0, 0)]);
    }
}
