use chrono::{DateTime, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        production::{ProductionOrderStatus, ProductionType},
        purchase_order::UserRef,
        stock::{LotDetail, LotStatus, PartialDate, StockBinRef},
    },
    errors::DomainError,
};

pub const MAX_PACKAGES_PER_LINE: i32 = 1000;
const QTY_SCALE: u32 = 6;

pub fn package_code(lot_code: &str, seq_no: i32) -> String {
    format!("{lot_code}-{seq_no:03}")
}

pub fn split_packages(qty_base: Decimal, count: u32) -> Option<Vec<Decimal>> {
    if count == 0 || qty_base <= Decimal::ZERO {
        return None;
    }
    let n = Decimal::from(count);
    let start = qty_base.normalize().scale().min(QTY_SCALE);
    let per = (start..=QTY_SCALE)
        .map(|dp| (qty_base / n).round_dp_with_strategy(dp, RoundingStrategy::ToZero))
        .find(|per| *per > Decimal::ZERO)?;
    let mut parts = vec![per.normalize(); count as usize - 1];
    parts.push((qty_base - per * (n - Decimal::ONE)).normalize());
    Some(parts)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PackageStatus {
    Active,
    Void,
}

impl PackageStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PackageStatus::Active => "ACTIVE",
            PackageStatus::Void => "VOID",
        }
    }
}

impl std::str::FromStr for PackageStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ACTIVE" => Ok(PackageStatus::Active),
            "VOID" => Ok(PackageStatus::Void),
            other => Err(DomainError::InvalidPackageStatus(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LabelKind {
    Package,
    LotStatus,
    Bin,
}

impl LabelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LabelKind::Package => "PACKAGE",
            LabelKind::LotStatus => "LOT_STATUS",
            LabelKind::Bin => "BIN",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageRecord {
    pub id: Uuid,
    pub package_code: String,
    pub lot_id: Uuid,
    pub seq_no: i32,
    pub qty_base: Decimal,
    pub status: PackageStatus,
    pub print_count: u64,
    pub last_printed_at: Option<DateTime<Utc>>,
    pub created_by: UserRef,
    pub voided_at: Option<DateTime<Utc>>,
    pub void_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageScan {
    pub package: PackageRecord,
    pub lot: LotDetail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanTarget {
    Package(Box<PackageScan>),
    Lot(Box<LotDetail>),
    Bin(StockBinRef),
    Item(ItemRef),
    Order(ScannedOrder),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedOrder {
    pub id: Uuid,
    pub order_number: String,
    pub batch_no: String,
    pub production_type: ProductionType,
    pub status: ProductionOrderStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageLabel {
    pub package_code: String,
    pub package_index: u64,
    pub package_total: u64,
    pub qty_base: Decimal,
    pub base_uom_code: String,
    pub item_code: String,
    pub item_name: String,
    pub lot_code: String,
    pub lot_status: LotStatus,
    pub vendor_lot_code: Option<String>,
    pub market_lot_code: Option<String>,
    pub manufacturer: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    pub source_number: Option<String>,
    pub received_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotStatusLabel {
    pub lot_code: String,
    pub item_code: String,
    pub item_name: String,
    pub status: LotStatus,
    pub status_at: Option<DateTime<Utc>>,
    pub status_by: Option<UserRef>,
    pub vendor_lot_code: Option<String>,
    pub market_lot_code: Option<String>,
    pub qty_base: Decimal,
    pub base_uom_code: String,
    pub manufacturer: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    pub source_number: Option<String>,
    pub received_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelData {
    Package(PackageLabel),
    LotStatus(LotStatusLabel),
    Bin(StockBinRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintedLabel {
    pub print_id: Uuid,
    pub target_id: Uuid,
    pub is_reprint: bool,
    pub data: LabelData,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn split(qty: &str, n: u32) -> Vec<String> {
        split_packages(d(qty), n)
            .unwrap()
            .into_iter()
            .map(|p| p.to_string())
            .collect()
    }

    #[test]
    fn splits_at_the_precision_of_the_quantity_with_remainder_last() {
        assert_eq!(split("100", 3), ["33", "33", "34"]);
        assert_eq!(split("100.5", 3), ["33.5", "33.5", "33.5"]);
        assert_eq!(split("240", 10), ["24"; 10]);
        assert_eq!(split("50", 1), ["50"]);
        assert_eq!(split("2", 3), ["0.6", "0.6", "0.8"]);
        assert_eq!(split("0.000003", 3), ["0.000001"; 3]);
        for (qty, n) in [("100", 3), ("2", 3), ("15.8", 7), ("0.001", 1)] {
            let sum: Decimal = split_packages(d(qty), n).unwrap().into_iter().sum();
            assert_eq!(sum, d(qty), "{qty}/{n}");
        }
        assert_eq!(split_packages(d("0.000002"), 3), None);
        assert_eq!(split_packages(d("10"), 0), None);
        assert_eq!(split_packages(Decimal::ZERO, 2), None);
    }

    #[test]
    fn codes_are_zero_padded_and_statuses_round_trip() {
        use std::str::FromStr;
        assert_eq!(package_code("LOT2611-0001", 3), "LOT2611-0001-003");
        assert_eq!(package_code("A1", 1234), "A1-1234");
        for s in [PackageStatus::Active, PackageStatus::Void] {
            assert_eq!(PackageStatus::from_str(s.as_str()).unwrap(), s);
        }
        assert_eq!(
            serde_json::to_value(LabelKind::LotStatus).unwrap(),
            "LOT_STATUS"
        );
    }
}
