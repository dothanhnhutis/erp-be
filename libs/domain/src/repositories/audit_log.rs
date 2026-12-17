use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    entities::audit_log::{AuditAction, AuditLogDetail, AuditLogRecord},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditActorFilter {
    System,
    User(Uuid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditCursor {
    pub changed_at: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Debug, Clone)]
pub struct AuditLogFilter {
    pub table_name: Option<String>,
    pub record_id: Option<String>,
    pub action: Option<AuditAction>,
    pub changed_by: Option<AuditActorFilter>,
    pub transaction_id: Option<String>,
    pub from: DateTime<Utc>,
    pub until: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLogSlice {
    pub items: Vec<AuditLogRecord>,
    pub next: Option<AuditCursor>,
}

pub trait AuditLogRepo: Send + Sync {
    fn list(
        &self,
        filter: &AuditLogFilter,
        after: Option<AuditCursor>,
        limit: u32,
    ) -> impl Future<Output = Result<AuditLogSlice, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
        changed_at: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<AuditLogDetail>, RepoError>> + Send;
}
