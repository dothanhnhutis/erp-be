pub mod batch_record;
pub mod case;
pub mod complaint;
pub mod deviation;
pub mod document;
pub mod equipment;
pub mod internal_audit;
pub mod spec;
pub mod test_report;
pub mod training;

use chrono::{DateTime, Utc};
use domain::entities::{
    operation_mode::OperationMode,
    quality::{
        QualityFile, ReleaseCheck, ReleaseCheckItem, ReleaseCheckKind, ReleaseCheckState, Signature,
    },
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{auth::serialize_dt_to_3millis, purchasing::UserRefResponse, stock::CoaResponse};

#[derive(Debug, Serialize)]
pub struct SignatureResponse {
    pub by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub at: DateTime<Utc>,
}

impl From<Signature> for SignatureResponse {
    fn from(s: Signature) -> Self {
        Self {
            by: s.by.into(),
            at: s.at,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionRequest {
    pub revision: i32,
}

impl Validate for RevisionRequest {
    fn validate(&self) -> Result<(), validator::ValidationErrors> {
        Ok(())
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct QualityFileRequest {
    #[validate(length(max = 500, message = "Ghi chú file tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct QualityFileResponse {
    pub id: Uuid,
    pub notes: Option<String>,
    pub file: CoaResponse,
}

impl From<QualityFile> for QualityFileResponse {
    fn from(f: QualityFile) -> Self {
        Self {
            id: f.id,
            notes: f.notes,
            file: f.file.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ReleaseCheckItemResponse {
    pub kind: ReleaseCheckKind,
    pub state: ReleaseCheckState,
}

impl From<ReleaseCheckItem> for ReleaseCheckItemResponse {
    fn from(i: ReleaseCheckItem) -> Self {
        Self {
            kind: i.kind,
            state: i.state,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ReleaseCheckResponse {
    pub mode: OperationMode,
    pub blocked: bool,
    pub items: Vec<ReleaseCheckItemResponse>,
}

impl From<ReleaseCheck> for ReleaseCheckResponse {
    fn from(c: ReleaseCheck) -> Self {
        Self {
            mode: c.mode,
            blocked: !c.blocking().is_empty(),
            items: c.items.into_iter().map(Into::into).collect(),
        }
    }
}
