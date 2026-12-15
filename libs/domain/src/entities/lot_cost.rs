use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::entities::{
    item::ItemRef,
    production::ProductionOrderRef,
    purchase_order::UserRef,
    stock::{LotSummary, MovementType, StockDocRef},
    stock_issue::IssueType,
    vendor::VendorRef,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostInvoiceRef {
    pub id: Uuid,
    pub invoice_number: String,
    pub vendor: VendorRef,
    pub series: Option<String>,
    pub number: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotCostAdjustmentRecord {
    pub id: Uuid,
    pub lot: LotSummary,
    pub item: ItemRef,
    pub invoice: CostInvoiceRef,
    pub reverses_adjustment_id: Option<Uuid>,
    pub adjusted_at: DateTime<Utc>,
    pub lot_qty_base: Decimal,
    pub amount_vnd: Decimal,
    pub unit_cost_delta_vnd: Decimal,
    pub old_unit_cost_vnd: Decimal,
    pub new_unit_cost_vnd: Decimal,
    pub remaining_qty_base: Decimal,
    pub remaining_value_vnd: Decimal,
    pub consumed_qty_base: Decimal,
    pub consumed_value_vnd: Decimal,
    pub created_by: UserRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostConsumption {
    pub document: StockDocRef,
    pub movement_type: MovementType,
    pub issue_type: Option<IssueType>,
    pub production_order: Option<ProductionOrderRef>,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotCostAdjustmentDetail {
    pub adjustment: LotCostAdjustmentRecord,
    pub consumption: Vec<CostConsumption>,
}
