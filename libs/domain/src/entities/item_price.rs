use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::entities::{currency::Currency, item::ItemRef, vendor::VendorRef};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceUnit {
    pub code: String,
    pub name: String,
    pub base_per_unit: Decimal,
}

impl PriceUnit {
    pub fn price(&self, per_base: Decimal) -> Decimal {
        per_base * self.base_per_unit
    }

    pub fn qty(&self, qty_base: Decimal) -> Decimal {
        if self.base_per_unit.is_zero() {
            qty_base
        } else {
            qty_base / self.base_per_unit
        }
    }
}

pub fn with_vat(amount: Decimal, vat_rate_pct: Decimal) -> Decimal {
    amount * (Decimal::ONE_HUNDRED + vat_rate_pct) / Decimal::ONE_HUNDRED
}

pub const PRICE_UNITS: [(&str, &str); 4] = [
    ("MASS", "KG"),
    ("VOLUME", "L"),
    ("COUNT", "PCS"),
    ("LENGTH", "M"),
];

pub fn price_unit_code(dimension: &str) -> Option<&'static str> {
    PRICE_UNITS
        .iter()
        .find(|(d, _)| *d == dimension)
        .map(|(_, code)| *code)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseOrderRef {
    pub id: Uuid,
    pub po_number: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricedLot {
    pub id: Uuid,
    pub lot_code: String,
    pub unit_cost_vnd: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchasePoint {
    pub gr_line_id: Uuid,
    pub gr_id: Uuid,
    pub gr_number: String,
    pub received_at: DateTime<Utc>,
    pub purchase_order: Option<PurchaseOrderRef>,
    pub vendor: Option<VendorRef>,
    pub seller_name: Option<String>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub qty_base: Decimal,
    pub price_base: Decimal,
    pub vat_rate_pct: Decimal,
    pub lot: Option<PricedLot>,
}

impl PurchasePoint {
    pub fn price_base_vnd(&self) -> Decimal {
        self.price_base * self.exchange_rate
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PriceRange {
    pub min: Decimal,
    pub max: Decimal,
    pub avg: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseStats {
    pub count: i64,
    pub qty_base: Decimal,
    pub vnd: PriceRange,
    pub vnd_with_vat: PriceRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockValue {
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    pub value_vnd_with_vat: Decimal,
}

impl StockValue {
    pub fn avg_cost_base(&self) -> Option<(Decimal, Decimal)> {
        (self.qty_base > Decimal::ZERO).then(|| {
            (
                self.value_vnd / self.qty_base,
                self.value_vnd_with_vat / self.qty_base,
            )
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemPrice {
    pub item: ItemRef,
    pub unit: PriceUnit,
    pub last: Option<PurchasePoint>,
    pub stats: Option<PurchaseStats>,
    pub stock: StockValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemPriceHistory {
    pub item: ItemRef,
    pub unit: PriceUnit,
    pub entries: Vec<PurchasePoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastOrderPrice {
    pub po_id: Uuid,
    pub po_number: String,
    pub order_date: chrono::NaiveDate,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub uom_code: String,
    pub conversion_factor: Decimal,
    pub unit_price: Decimal,
    pub unit_price_base: Decimal,
    pub vat_rate_pct: Decimal,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_unit_converts_base_prices_and_quantities() {
        let kg = PriceUnit {
            code: "KG".into(),
            name: "Kilôgam".into(),
            base_per_unit: Decimal::from(1000),
        };
        assert_eq!(kg.price(Decimal::new(25, 0)), Decimal::from(25_000));
        assert_eq!(kg.qty(Decimal::from(2500)), Decimal::new(25, 1));
        let odd = PriceUnit {
            base_per_unit: Decimal::ZERO,
            ..kg
        };
        assert_eq!(odd.qty(Decimal::from(7)), Decimal::from(7));
    }

    #[test]
    fn vat_is_added_on_top() {
        assert_eq!(
            with_vat(Decimal::from(100_000), Decimal::from(8)),
            Decimal::from(108_000)
        );
        assert_eq!(
            with_vat(Decimal::from(100_000), Decimal::ZERO),
            Decimal::from(100_000)
        );
    }

    #[test]
    fn price_unit_follows_dimension() {
        assert_eq!(price_unit_code("MASS"), Some("KG"));
        assert_eq!(price_unit_code("COUNT"), Some("PCS"));
        assert_eq!(price_unit_code("VOLUME"), Some("L"));
        assert_eq!(price_unit_code("PACK"), None);
    }

    #[test]
    fn stock_average_needs_quantity() {
        let empty = StockValue {
            qty_base: Decimal::ZERO,
            value_vnd: Decimal::ZERO,
            value_vnd_with_vat: Decimal::ZERO,
        };
        assert_eq!(empty.avg_cost_base(), None);
        let some = StockValue {
            qty_base: Decimal::from(4),
            value_vnd: Decimal::from(100),
            value_vnd_with_vat: Decimal::from(110),
        };
        assert_eq!(
            some.avg_cost_base(),
            Some((Decimal::from(25), Decimal::new(275, 1)))
        );
    }
}
