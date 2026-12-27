use chrono::{DateTime, Utc};
use domain::entities::operation_mode::{GmpReadiness, OperationMode, OperationModeChange};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{auth::serialize_dt_to_3millis, purchasing::UserRefResponse};

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ChangeOperationModeRequest {
    pub mode: OperationMode,
    #[validate(length(max = 500, message = "Lý do tối đa 500 ký tự"))]
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct OperationModeResponse {
    pub mode: OperationMode,
}

#[derive(Debug, Serialize)]
pub struct OperationModeChangeResponse {
    pub id: Uuid,
    pub mode: OperationMode,
    pub reason: String,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<OperationModeChange> for OperationModeChangeResponse {
    fn from(c: OperationModeChange) -> Self {
        Self {
            id: c.id,
            mode: c.mode,
            reason: c.reason,
            created_by: c.created_by.into(),
            created_at: c.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct GmpReadinessResponse {
    pub missing_coa: u64,
    pub expired_in_stock: u64,
    pub expired_in_use: u64,
    pub untested: u64,
    pub sale_blocked: u64,
    pub warehouse_accepted: u64,
    pub items_without_spec: u64,
}

impl From<GmpReadiness> for GmpReadinessResponse {
    fn from(r: GmpReadiness) -> Self {
        Self {
            missing_coa: r.missing_coa,
            expired_in_stock: r.expired_in_stock,
            expired_in_use: r.expired_in_use,
            untested: r.untested,
            sale_blocked: r.sale_blocked,
            warehouse_accepted: r.warehouse_accepted,
            items_without_spec: r.items_without_spec,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct OperationModeOverviewResponse {
    pub mode: OperationMode,
    pub readiness: GmpReadinessResponse,
    pub history: Vec<OperationModeChangeResponse>,
}
