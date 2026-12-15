use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::entities::{
    item::ItemRef,
    purchase_order::UserRef,
    stock::{LotStatus, StockBinRef, StockDocStatus, VendorLotRef},
    warehouse::BinType,
};

pub fn opening_bin_allowed(status: LotStatus, bin_type: BinType) -> bool {
    match status {
        LotStatus::Quarantine => bin_type == BinType::Temporary,
        LotStatus::Released => matches!(bin_type, BinType::Preservation | BinType::Temporary),
        LotStatus::Rejected => matches!(bin_type, BinType::Returns | BinType::Disposal),
        LotStatus::Retest => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotCodeRef {
    pub id: Uuid,
    pub lot_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOpeningRecord {
    pub id: Uuid,
    pub opening_number: String,
    pub opening_date: NaiveDate,
    pub status: StockDocStatus,
    pub notes: Option<String>,
    pub line_count: u64,
    pub total_value_vnd: Decimal,
    pub created_by: UserRef,
    pub posted_by: Option<UserRef>,
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOpeningLineRecord {
    pub id: Uuid,
    pub opening_id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub bin: StockBinRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub lot_code: Option<String>,
    pub vendor_lot: Option<VendorLotRef>,
    pub lot_status: LotStatus,
    pub unit_cost_vnd: Decimal,
    pub value_vnd: Decimal,
    pub lot: Option<LotCodeRef>,
    pub package_count: Option<i32>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOpeningDetail {
    pub opening: StockOpeningRecord,
    pub lines: Vec<StockOpeningLineRecord>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bin_type_must_match_lot_status() {
        use BinType::*;
        use LotStatus::*;
        let allowed = |s| {
            [Temporary, Preservation, Disposal, Returns]
                .into_iter()
                .filter(|b| opening_bin_allowed(s, *b))
                .collect::<Vec<_>>()
        };
        assert_eq!(allowed(Quarantine), [Temporary]);
        assert_eq!(allowed(Released), [Temporary, Preservation]);
        assert_eq!(allowed(Rejected), [Disposal, Returns]);
        assert!(allowed(Retest).is_empty());
    }
}
