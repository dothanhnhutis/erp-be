use chrono::{DateTime, Utc};
use domain::entities::document_event::{DocumentAction, DocumentEventRecord};
use serde::Serialize;
use uuid::Uuid;

use crate::dto::{auth::serialize_dt_to_3millis, purchasing::UserRefResponse};

#[derive(Debug, Serialize)]
pub struct DocumentEventResponse {
    pub id: Uuid,
    pub action: DocumentAction,
    pub reason: Option<String>,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<DocumentEventRecord> for DocumentEventResponse {
    fn from(e: DocumentEventRecord) -> Self {
        Self {
            id: e.id,
            action: e.action,
            reason: e.reason,
            created_by: e.created_by.into(),
            created_at: e.created_at,
        }
    }
}
