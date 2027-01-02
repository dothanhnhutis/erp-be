use domain::entities::{
    stock::StockDocStatus,
    weighing::{WeighingLine, WeighingMaterial, WeighingOutcome, WeighingSlip, WeighingView},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    production::ProductionOrderResponse, purchasing::ItemRefResponse,
    stock_issue::StockIssueLineResponse,
};

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct WeighRequest {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub material_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AbortLineRequest {
    pub issue_line_id: Uuid,
    pub return_qty: Decimal,
    pub storage_bin_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AbortOrderRequest {
    pub reason: String,
    #[serde(default)]
    pub lines: Vec<AbortLineRequest>,
}

#[derive(Debug, Serialize)]
pub struct WeighingSlipResponse {
    pub id: Uuid,
    pub issue_number: String,
}

impl From<WeighingSlip> for WeighingSlipResponse {
    fn from(s: WeighingSlip) -> Self {
        Self {
            id: s.id,
            issue_number: s.issue_number,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WeighingMaterialResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub phase_code: Option<String>,
    pub item: ItemRefResponse,
    pub is_stock_tracked: bool,
    pub required_qty_base: Decimal,
    pub taken_qty_base: Decimal,
    pub weighed_qty_base: Decimal,
}

impl From<WeighingMaterial> for WeighingMaterialResponse {
    fn from(m: WeighingMaterial) -> Self {
        Self {
            taken_qty_base: m.taken_qty_base().normalize(),
            id: m.id,
            line_no: m.line_no,
            phase_code: m.phase_code,
            item: m.item.into(),
            is_stock_tracked: m.is_stock_tracked,
            required_qty_base: m.required_qty_base.normalize(),
            weighed_qty_base: m.weighed_qty_base.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WeighingLineResponse {
    #[serde(flatten)]
    pub line: StockIssueLineResponse,
    pub issue_id: Uuid,
    pub issue_number: String,
    pub issue_status: StockDocStatus,
    pub left_qty: Decimal,
    pub left_qty_base: Decimal,
}

impl From<WeighingLine> for WeighingLineResponse {
    fn from(l: WeighingLine) -> Self {
        Self {
            left_qty: l.left_qty().normalize(),
            left_qty_base: l.left_qty_base.normalize(),
            line: l.line.into(),
            issue_id: l.issue_id,
            issue_number: l.issue_number,
            issue_status: l.issue_status,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WeighingResponse {
    pub order: ProductionOrderResponse,
    pub open_slip: Option<WeighingSlipResponse>,
    pub materials: Vec<WeighingMaterialResponse>,
    pub lines: Vec<WeighingLineResponse>,
}

impl From<WeighingView> for WeighingResponse {
    fn from(v: WeighingView) -> Self {
        Self {
            order: v.order.into(),
            open_slip: v.open_slip.map(Into::into),
            materials: v.materials.into_iter().map(Into::into).collect(),
            lines: v.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WeighingOutcomeResponse {
    pub weighing: WeighingResponse,
    pub line_id: Uuid,
    pub dropped_lines: u64,
}

impl From<WeighingOutcome> for WeighingOutcomeResponse {
    fn from(o: WeighingOutcome) -> Self {
        Self {
            weighing: o.view.into(),
            line_id: o.line_id,
            dropped_lines: o.dropped_lines,
        }
    }
}
