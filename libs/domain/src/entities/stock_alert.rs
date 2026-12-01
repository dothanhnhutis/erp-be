//! Cảnh báo kho: lô sắp / đã hết hạn, lô đến ngày kiểm lại, hàng dưới tồn tối thiểu.
//!
//! - Chỉ tính lô còn tồn (> 0). Hạn dùng theo lô NCC; lô hết hạn TỪ ngày hạn dùng.
//! - Quá ngày kiểm lại chỉ cảnh báo, không chặn xuất (muốn chặn: QC tạm giữ lô).
//! - Tồn thấp: tồn dùng được = lô đã duyệt còn hạn (trừ phần giữ cho lệnh SX) + lô chờ QC còn
//!   hạn + PO đang về; không tính lô bị loại hoặc đã hết hạn.

use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::entities::{
    item::ItemRef,
    stock::{LotBalance, LotSummary},
};

/// Ngưỡng mặc định (cấu hình `STOCK_EXPIRY_WARNING_DAYS`, `STOCK_RETEST_WARNING_DAYS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertSettings {
    /// Báo trước hạn dùng bao nhiêu ngày, khi hàng không đặt `expiry_warning_days`.
    pub expiry_warning_days: i32,
    /// Báo trước ngày kiểm lại bao nhiêu ngày.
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

/// Lô còn tồn, sắp hết hạn hoặc đã hết hạn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpiringLot {
    pub item: ItemRef,
    /// Có `expiry` (luôn có với dòng cảnh báo) và `is_expired`.
    pub lot: LotSummary,
    /// Số ngày tới hạn dùng; ≤ 0 = đã hết hạn.
    pub days_left: i32,
    /// Ngưỡng cảnh báo đã áp cho lô này (theo tham số, theo hàng, hoặc mặc định).
    pub warning_days: i32,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    /// Vị trí còn tồn (trong phạm vi kho đang lọc), theo mã kho / khu / vị trí.
    pub balances: Vec<LotBalance>,
}

/// Lô đã duyệt còn tồn, đã đến hoặc sắp đến ngày kiểm lại.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetestDueLot {
    pub item: ItemRef,
    pub lot: LotSummary,
    pub retest_date: NaiveDate,
    /// Số ngày tới ngày kiểm lại; ≤ 0 = đã đến / quá ngày.
    pub days_left: i32,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    pub balances: Vec<LotBalance>,
}

/// Hàng có tồn dùng được + PO đang về thấp hơn tồn tối thiểu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LowStockItem {
    pub item: ItemRef,
    pub min_stock_qty_base: Decimal,
    pub reorder_qty_base: Option<Decimal>,
    /// Lô đã duyệt, chưa hết hạn, trừ phần đang giữ cho lệnh sản xuất.
    pub released_qty_base: Decimal,
    /// Lô chờ QC, chưa hết hạn.
    pub quarantine_qty_base: Decimal,
    /// Dòng PO đã xác nhận còn chưa nhận đủ (mọi kho: PO chưa gắn kho).
    pub on_order_qty_base: Decimal,
}

impl LowStockItem {
    pub fn available_qty_base(&self) -> Decimal {
        self.released_qty_base + self.quarantine_qty_base + self.on_order_qty_base
    }

    /// Thiếu so với tồn tối thiểu (0 nếu đủ).
    pub fn shortage_qty_base(&self) -> Decimal {
        (self.min_stock_qty_base - self.available_qty_base()).max(Decimal::ZERO)
    }

    /// Gợi ý đặt: lượng thiếu, nhưng không ít hơn lượng đặt gợi ý của hàng.
    pub fn suggested_order_qty_base(&self) -> Decimal {
        let shortage = self.shortage_qty_base();
        match self.reorder_qty_base {
            Some(reorder) if shortage > Decimal::ZERO => shortage.max(reorder),
            _ => shortage,
        }
    }
}

/// Số đếm cho huy hiệu trên erp-web (theo ngưỡng mặc định của từng hàng).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AlertCounts {
    /// Lô còn tồn đã hết hạn.
    pub expired: u64,
    /// Lô còn tồn sắp hết hạn (chưa hết).
    pub expiring: u64,
    pub retest_due: u64,
    pub low_stock: u64,
}

impl AlertCounts {
    pub fn is_empty(&self) -> bool {
        self.expired == 0 && self.expiring == 0 && self.retest_due == 0 && self.low_stock == 0
    }
}

/// Dữ kiện của thông báo cảnh báo hằng ngày: số đếm + vài dòng đầu mỗi nhóm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertDigest {
    /// Ngày (giờ VN) lúc tính.
    pub date: NaiveDate,
    pub counts: AlertCounts,
    /// Hết hạn sớm nhất trước.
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
        // Đủ hàng → không gợi ý đặt, kể cả có lượng đặt gợi ý.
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
