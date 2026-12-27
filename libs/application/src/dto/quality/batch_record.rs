use chrono::{DateTime, Utc};
use domain::{
    entities::{
        production::{ProductionOrderStatus, ProductionType},
        quality::{
            DocStatus,
            batch_record::{
                BatchLot, BatchMaterial, BatchOrder, BatchRecord, BatchRecordDetail, BatchStep,
                BatchStepPlan, StepSection,
            },
        },
    },
    pagination::PageRequest,
    repositories::quality::batch_record::BatchRecordFilter,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::{
    SignatureResponse,
    spec::{CriterionRequest, CriterionResponse},
};
use crate::dto::{
    auth::serialize_dt_to_3millis,
    document_event::DocumentEventResponse,
    pagination::{normalize_search, page_request, serialize_opt_dt_to_3millis},
    purchasing::{ItemRefResponse, UserRefResponse},
};

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct StepPlanRequest {
    pub section: StepSection,
    #[validate(nested)]
    pub criterion: CriterionRequest,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReplaceStepsRequest {
    pub revision: i32,
    #[validate(nested)]
    pub steps: Vec<StepPlanRequest>,
}

#[derive(Debug, Serialize)]
pub struct StepPlanResponse {
    pub section: StepSection,
    #[serde(flatten)]
    pub criterion: CriterionResponse,
}

impl From<BatchStepPlan> for StepPlanResponse {
    fn from(s: BatchStepPlan) -> Self {
        Self {
            section: s.section,
            criterion: s.criterion.into(),
        }
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct BatchRecordListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub order_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub status: Option<DocStatus>,
}

impl BatchRecordListQuery {
    pub fn into_filter(self) -> (BatchRecordFilter, PageRequest) {
        (
            BatchRecordFilter {
                q: normalize_search(self.q),
                order_id: self.order_id,
                item_id: self.item_id,
                status: self.status,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateBatchRecordRequest {
    pub order_id: Uuid,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateBatchRecordRequest {
    pub revision: i32,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[validate(length(max = 1000, message = "Giải thích hiệu suất tối đa 1000 ký tự"))]
    pub yield_notes: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct RecordStepRequest {
    pub value: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi nhận thực tế tối đa 500 ký tự"))]
    pub observed: Option<String>,
    pub passed: Option<bool>,
    #[validate(length(max = 255, message = "Thiết bị sử dụng tối đa 255 ký tự"))]
    pub equipment: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    #[validate(length(max = 1000, message = "Lý do sửa tối đa 1000 ký tự"))]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CheckStepRequest {
    pub done_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct BatchOrderResponse {
    pub id: Uuid,
    pub order_number: String,
    pub batch_no: String,
    pub production_type: ProductionType,
    pub status: ProductionOrderStatus,
    pub bom_id: Uuid,
    pub bom_version: i32,
    pub planned_qty_base: Decimal,
    pub produced_qty_base: Option<Decimal>,
}

impl From<BatchOrder> for BatchOrderResponse {
    fn from(o: BatchOrder) -> Self {
        Self {
            id: o.id,
            order_number: o.order_number,
            batch_no: o.batch_no,
            production_type: o.production_type,
            status: o.status,
            bom_id: o.bom_id,
            bom_version: o.bom_version,
            planned_qty_base: o.planned_qty_base.normalize(),
            produced_qty_base: o.produced_qty_base.map(|q| q.normalize()),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BatchRecordResponse {
    pub id: Uuid,
    pub record_number: String,
    pub order: BatchOrderResponse,
    pub item: ItemRefResponse,
    pub revision: i32,
    pub status: DocStatus,
    pub steps_total: u64,
    pub steps_checked: u64,
    pub steps_failed: u64,
    pub notes: Option<String>,
    pub yield_notes: Option<String>,
    pub review_notes: Option<String>,
    pub created_by: UserRefResponse,
    pub submitted: Option<SignatureResponse>,
    pub approved: Option<SignatureResponse>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<BatchRecord> for BatchRecordResponse {
    fn from(r: BatchRecord) -> Self {
        Self {
            id: r.id,
            record_number: r.record_number,
            order: r.order.into(),
            item: r.item.into(),
            revision: r.revision,
            status: r.status,
            steps_total: r.steps_total,
            steps_checked: r.steps_checked,
            steps_failed: r.steps_failed,
            notes: r.notes,
            yield_notes: r.yield_notes,
            review_notes: r.review_notes,
            created_by: r.created_by.into(),
            submitted: r.submitted.map(Into::into),
            approved: r.approved.map(Into::into),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BatchStepResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub section: StepSection,
    #[serde(flatten)]
    pub criterion: CriterionResponse,
    pub from_bom: bool,
    pub value: Option<Decimal>,
    pub observed: Option<String>,
    pub passed: Option<bool>,
    pub equipment: Option<String>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub ended_at: Option<DateTime<Utc>>,
    pub done: Option<SignatureResponse>,
    pub checked: Option<SignatureResponse>,
    pub correction_reason: Option<String>,
}

impl From<BatchStep> for BatchStepResponse {
    fn from(s: BatchStep) -> Self {
        Self {
            id: s.id,
            line_no: s.line_no,
            section: s.section,
            criterion: s.criterion.into(),
            from_bom: s.from_bom,
            value: s.value.map(|v| v.normalize()),
            observed: s.observed,
            passed: s.passed,
            equipment: s.equipment,
            started_at: s.started_at,
            ended_at: s.ended_at,
            done: s.done.map(Into::into),
            checked: s.checked.map(Into::into),
            correction_reason: s.correction_reason,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BatchMaterialResponse {
    pub item: ItemRefResponse,
    pub lot_id: Uuid,
    pub lot_code: String,
    pub vendor_lot_code: Option<String>,
    pub qty_base: Decimal,
}

impl From<BatchMaterial> for BatchMaterialResponse {
    fn from(m: BatchMaterial) -> Self {
        Self {
            item: m.item.into(),
            lot_id: m.lot_id,
            lot_code: m.lot_code,
            vendor_lot_code: m.vendor_lot_code,
            qty_base: m.qty_base.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BatchLotResponse {
    pub id: Uuid,
    pub lot_code: String,
}

impl From<BatchLot> for BatchLotResponse {
    fn from(l: BatchLot) -> Self {
        Self {
            id: l.id,
            lot_code: l.lot_code,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BatchRecordDetailResponse {
    #[serde(flatten)]
    pub record: BatchRecordResponse,
    pub lots: Vec<BatchLotResponse>,
    pub steps: Vec<BatchStepResponse>,
    pub materials: Vec<BatchMaterialResponse>,
    pub events: Vec<DocumentEventResponse>,
}

impl From<BatchRecordDetail> for BatchRecordDetailResponse {
    fn from(d: BatchRecordDetail) -> Self {
        Self {
            record: d.record.into(),
            lots: d.lots.into_iter().map(Into::into).collect(),
            steps: d.steps.into_iter().map(Into::into).collect(),
            materials: d.materials.into_iter().map(Into::into).collect(),
            events: d.events.into_iter().map(Into::into).collect(),
        }
    }
}
