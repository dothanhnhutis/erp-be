//! Điều chỉnh giá vốn lô (`lot_cost_adjustments`, chỉ ghi thêm) do hoá đơn NCC gây ra.
//!
//! - Mỗi (hoá đơn, lô) một dòng lúc ghi sổ hoá đơn; huỷ hoá đơn thêm một dòng đảo (`−chênh lệch`).
//! - Phần còn tồn đã nằm trong sổ kho (bút toán `COST_ADJUSTMENT` chỉ có giá trị); phần đã ra khỏi
//!   lô (`consumed_*`) chỉ ghi số liệu để kế toán xử lý, kèm chi tiết theo chứng từ
//!   ([`CostConsumption`]).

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

/// Hoá đơn gây ra điều chỉnh.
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
    /// Dòng đảo (huỷ hoá đơn): trỏ điều chỉnh gốc.
    pub reverses_adjustment_id: Option<Uuid>,
    pub adjusted_at: DateTime<Utc>,
    /// Lượng nhập của lô (đơn vị chính) — mẫu số của chênh lệch / đơn vị.
    pub lot_qty_base: Decimal,
    /// Tổng chênh lệch của lô (VND).
    pub amount_vnd: Decimal,
    pub unit_cost_delta_vnd: Decimal,
    pub old_unit_cost_vnd: Decimal,
    pub new_unit_cost_vnd: Decimal,
    /// Phần còn tồn lúc điều chỉnh (đã ghi vào sổ kho).
    pub remaining_qty_base: Decimal,
    pub remaining_value_vnd: Decimal,
    /// Phần đã ra khỏi lô = lượng nhập − còn tồn; giá trị = tổng − phần còn tồn.
    pub consumed_qty_base: Decimal,
    pub consumed_value_vnd: Decimal,
    pub created_by: UserRef,
}

/// Một chứng từ đã lấy hàng ra khỏi lô trước lần điều chỉnh (ròng sau bút toán đảo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostConsumption {
    pub document: StockDocRef,
    /// Loại bút toán chính của chứng từ với lô (vd `ISSUE`, `ADJUSTMENT`).
    pub movement_type: MovementType,
    /// Phiếu xuất: loại phiếu; xuất cho sản xuất thì có lệnh.
    pub issue_type: Option<IssueType>,
    pub production_order: Option<ProductionOrderRef>,
    /// Dương = ra khỏi lô (đơn vị chính).
    pub qty_base: Decimal,
    /// `round(qty_base × chênh lệch / đơn vị, 2)`.
    pub value_vnd: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotCostAdjustmentDetail {
    pub adjustment: LotCostAdjustmentRecord,
    /// Theo thời điểm chứng từ đầu tiên chạm lô.
    pub consumption: Vec<CostConsumption>,
}
