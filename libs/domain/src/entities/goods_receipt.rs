use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        item::ItemRef,
        purchase_order::UserRef,
        stock::{CoaFile, LotStatus, StockBinRef, StockDocStatus, VendorLotRef},
        stock_opening::opening_bin_allowed,
        vendor::VendorRef,
        warehouse::BinType,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GrSourceType {
    PurchaseOrder,
    Direct,
}

impl GrSourceType {
    pub const ALL: [GrSourceType; 2] = [GrSourceType::PurchaseOrder, GrSourceType::Direct];

    pub fn as_str(self) -> &'static str {
        match self {
            GrSourceType::PurchaseOrder => "PURCHASE_ORDER",
            GrSourceType::Direct => "DIRECT",
        }
    }
}

impl std::str::FromStr for GrSourceType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        GrSourceType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidGrSourceType(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReceiptCheckMethod {
    Label,
    CoaPaper,
    CoaEmail,
}

impl ReceiptCheckMethod {
    pub const ALL: [ReceiptCheckMethod; 3] = [
        ReceiptCheckMethod::Label,
        ReceiptCheckMethod::CoaPaper,
        ReceiptCheckMethod::CoaEmail,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ReceiptCheckMethod::Label => "LABEL",
            ReceiptCheckMethod::CoaPaper => "COA_PAPER",
            ReceiptCheckMethod::CoaEmail => "COA_EMAIL",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ReceiptCheckMethod::Label => "nhãn phụ",
            ReceiptCheckMethod::CoaPaper => "COA giấy",
            ReceiptCheckMethod::CoaEmail => "COA qua mail",
        }
    }
}

impl std::str::FromStr for ReceiptCheckMethod {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ReceiptCheckMethod::ALL
            .into_iter()
            .find(|m| m.as_str() == s)
            .ok_or_else(|| DomainError::InvalidReceiptCheck(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptCheck {
    pub method: Option<ReceiptCheckMethod>,
    pub matched: bool,
    pub notes: Option<String>,
}

impl Default for ReceiptCheck {
    fn default() -> Self {
        Self {
            method: None,
            matched: true,
            notes: None,
        }
    }
}

pub fn receipt_lot_status(quarantine: bool) -> LotStatus {
    if quarantine {
        LotStatus::Quarantine
    } else {
        LotStatus::Released
    }
}

pub fn receipt_bin_allowed(quarantine: bool, bin_type: BinType) -> bool {
    opening_bin_allowed(receipt_lot_status(quarantine), bin_type)
}

pub fn allocate_extra_cost(extra: Decimal, lines: &[(Decimal, Decimal)]) -> Vec<Decimal> {
    let Some(last) = lines.len().checked_sub(1) else {
        return Vec::new();
    };
    let value_total: Decimal = lines.iter().map(|(value, _)| *value).sum();
    let by_value = value_total > Decimal::ZERO;
    let total = if by_value {
        value_total
    } else {
        lines.iter().map(|(_, qty)| *qty).sum()
    };
    if extra.is_zero() || total <= Decimal::ZERO {
        let mut out = vec![Decimal::ZERO; lines.len()];
        out[last] = extra;
        return out;
    }
    let mut out = Vec::with_capacity(lines.len());
    let mut given = Decimal::ZERO;
    for (value, qty) in &lines[..last] {
        let weight = if by_value { *value } else { *qty };
        let share = extra
            .checked_mul(weight)
            .map(|p| p / total)
            .unwrap_or_else(|| extra * (weight / total))
            .round_dp_with_strategy(2, RoundingStrategy::ToZero);
        given += share;
        out.push(share);
    }
    out.push(extra - given);
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodsReceiptRecord {
    pub id: Uuid,
    pub gr_number: String,
    pub source_type: GrSourceType,
    pub vendor: Option<VendorRef>,
    pub seller_name: Option<String>,
    pub invoice_no: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub invoice_file: Option<CoaFile>,
    pub delivery_note_no: Option<String>,
    pub received_at: DateTime<Utc>,
    pub received_by: UserRef,
    pub status: StockDocStatus,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub extra_cost: Decimal,
    pub extra_cost_notes: Option<String>,
    pub notes: Option<String>,
    pub line_count: u64,
    pub goods_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub po_numbers: Vec<String>,
    pub posted_by: Option<UserRef>,
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoLineRef {
    pub id: Uuid,
    pub po_id: Uuid,
    pub po_number: String,
    pub line_no: i32,
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    pub received_qty_base: Decimal,
    pub unit_price: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedLot {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
    pub unit_cost_vnd: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodsReceiptLineRecord {
    pub id: Uuid,
    pub gr_id: Uuid,
    pub line_no: i32,
    pub po_line: Option<PoLineRef>,
    pub item: ItemRef,
    pub vendor_item_code: Option<String>,
    pub vendor_item_name: Option<String>,
    pub requires_qc: bool,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub received_qty: Decimal,
    pub received_qty_base: Decimal,
    pub invoice_qty: Decimal,
    pub invoice_qty_base: Decimal,
    pub bin: StockBinRef,
    pub vendor_lot: Option<VendorLotRef>,
    pub unit_cost: Decimal,
    pub line_amount: Decimal,
    pub allocated_cost: Decimal,
    pub exchange_rate: Decimal,
    pub package_count: Option<i32>,
    pub lot: Option<ReceivedLot>,
    pub check: ReceiptCheck,
    pub delivery_note_no: Option<String>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoodsReceiptDetail {
    pub receipt: GoodsReceiptRecord,
    pub lines: Vec<GoodsReceiptLineRecord>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn source_type_round_trips() {
        for t in GrSourceType::ALL {
            assert_eq!(GrSourceType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        assert!(GrSourceType::from_str("PO").is_err());
    }

    #[test]
    fn qc_items_go_to_temporary_bins_only() {
        use BinType::*;
        let allowed = |qc| {
            [Temporary, Preservation, Disposal, Returns]
                .into_iter()
                .filter(|b| receipt_bin_allowed(qc, *b))
                .collect::<Vec<_>>()
        };
        assert_eq!(allowed(true), [Temporary]);
        assert_eq!(allowed(false), [Temporary, Preservation]);
        assert_eq!(receipt_lot_status(true), LotStatus::Quarantine);
        assert_eq!(receipt_lot_status(false), LotStatus::Released);
    }

    #[test]
    fn extra_cost_follows_value_and_rounds_down_with_remainder_on_last_line() {
        let lines = [(d("10"), d("1")), (d("10"), d("5")), (d("10"), d("9"))];
        assert_eq!(
            allocate_extra_cost(d("100"), &lines),
            [d("33.33"), d("33.33"), d("33.34")]
        );
        let lines = [(d("300"), d("1")), (d("100"), d("100"))];
        assert_eq!(
            allocate_extra_cost(d("50"), &lines),
            [d("37.50"), d("12.50")]
        );
        let lines = [(d("1"), d("1")), (d("1"), d("1")), (d("0.01"), d("1"))];
        let out = allocate_extra_cost(d("0.05"), &lines);
        assert_eq!(out.iter().copied().sum::<Decimal>(), d("0.05"));
        assert!(out.iter().all(|x| *x >= Decimal::ZERO), "{out:?}");
    }

    #[test]
    fn extra_cost_falls_back_to_quantity_and_handles_trivial_cases() {
        let lines = [(d("0"), d("3")), (d("0"), d("1"))];
        assert_eq!(allocate_extra_cost(d("8"), &lines), [d("6"), d("2")]);
        assert_eq!(allocate_extra_cost(d("0"), &lines), [d("0"), d("0")]);
        assert_eq!(
            allocate_extra_cost(d("7.5"), &[(d("9"), d("1"))]),
            [d("7.5")]
        );
        assert!(allocate_extra_cost(d("5"), &[]).is_empty());
        let extra = d("9999999999999.99");
        let lines = vec![(d("9999999999999.99"), d("1")); 500];
        let out = allocate_extra_cost(extra, &lines);
        assert_eq!(out.iter().copied().sum::<Decimal>(), extra);
    }
}
