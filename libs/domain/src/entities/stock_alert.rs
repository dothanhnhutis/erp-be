use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::entities::{
    item::ItemRef,
    stock::{LotBalance, LotSummary},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertSettings {
    pub expiry_warning_days: i32,
    pub retest_warning_days: i32,
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            expiry_warning_days: 90,
            retest_warning_days: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpiringLot {
    pub item: ItemRef,
    pub lot: LotSummary,
    pub days_left: i32,
    pub warning_days: i32,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    pub balances: Vec<LotBalance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetestDueLot {
    pub item: ItemRef,
    pub lot: LotSummary,
    pub retest_date: NaiveDate,
    pub days_left: i32,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    pub balances: Vec<LotBalance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LowStockItem {
    pub item: ItemRef,
    pub min_stock_qty_base: Decimal,
    pub reorder_qty_base: Option<Decimal>,
    pub released_qty_base: Decimal,
    pub quarantine_qty_base: Decimal,
    pub on_order_qty_base: Decimal,
}

impl LowStockItem {
    pub fn available_qty_base(&self) -> Decimal {
        self.released_qty_base + self.quarantine_qty_base + self.on_order_qty_base
    }

    pub fn shortage_qty_base(&self) -> Decimal {
        (self.min_stock_qty_base - self.available_qty_base()).max(Decimal::ZERO)
    }

    pub fn suggested_order_qty_base(&self) -> Decimal {
        let shortage = self.shortage_qty_base();
        match self.reorder_qty_base {
            Some(reorder) if shortage > Decimal::ZERO => shortage.max(reorder),
            _ => shortage,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AlertCounts {
    pub expired: u64,
    pub expiring: u64,
    pub retest_due: u64,
    pub low_stock: u64,
}

impl AlertCounts {
    pub fn is_empty(&self) -> bool {
        self.expired == 0 && self.expiring == 0 && self.retest_due == 0 && self.low_stock == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertDigest {
    pub date: NaiveDate,
    pub counts: AlertCounts,
    pub expired: Vec<ExpiringLot>,
    pub expiring: Vec<ExpiringLot>,
    pub retest_due: Vec<RetestDueLot>,
    pub low_stock: Vec<LowStockItem>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use uuid::Uuid;

    use super::*;
    use crate::entities::item::ItemType;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn low(
        min: &str,
        reorder: Option<&str>,
        released: &str,
        quarantine: &str,
        on_order: &str,
    ) -> LowStockItem {
        LowStockItem {
            item: ItemRef {
                id: Uuid::nil(),
                code: "GLY".into(),
                name: "Glycerin".into(),
                item_type: ItemType::RawMaterial,
                base_uom_code: "KG".into(),
                is_active: true,
            },
            min_stock_qty_base: d(min),
            reorder_qty_base: reorder.map(d),
            released_qty_base: d(released),
            quarantine_qty_base: d(quarantine),
            on_order_qty_base: d(on_order),
        }
    }

    #[test]
    fn shortage_counts_quarantine_and_incoming_purchase_orders() {
        let item = low("100", None, "30", "20", "10");
        assert_eq!(item.available_qty_base(), d("60"));
        assert_eq!(item.shortage_qty_base(), d("40"));
        assert_eq!(item.suggested_order_qty_base(), d("40"));
    }

    #[test]
    fn suggestion_is_at_least_the_reorder_quantity() {
        assert_eq!(
            low("100", Some("250"), "30", "0", "0").suggested_order_qty_base(),
            d("250")
        );
        assert_eq!(
            low("100", Some("25"), "30", "0", "0").suggested_order_qty_base(),
            d("70")
        );
        let enough = low("100", Some("250"), "80", "10", "10");
        assert_eq!(enough.shortage_qty_base(), Decimal::ZERO);
        assert_eq!(enough.suggested_order_qty_base(), Decimal::ZERO);
    }

    #[test]
    fn empty_counts_mean_nothing_to_report() {
        assert!(AlertCounts::default().is_empty());
        assert!(
            !AlertCounts {
                retest_due: 1,
                ..Default::default()
            }
            .is_empty()
        );
    }
}
