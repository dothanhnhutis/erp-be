use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use super::Refusable;
use crate::{
    entities::quality::equipment::{
        Equipment, EquipmentContent, EquipmentKind, EquipmentLog, EquipmentLogKind,
    },
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

#[derive(Debug, Clone, Default)]
pub struct EquipmentFilter {
    pub q: Option<String>,
    pub kind: Option<EquipmentKind>,
    pub is_active: Option<bool>,
    pub attention: bool,
}

#[derive(Debug, Clone)]
pub struct NewEquipmentLog {
    pub kind: EquipmentLogKind,
    pub performed_at: DateTime<Utc>,
    pub details: String,
    pub reading: Option<String>,
    pub passed: bool,
    pub next_due_on: Option<NaiveDate>,
}

type Write = Result<Refusable<Equipment>, RepoError>;

pub trait EquipmentRepo: Send + Sync {
    fn list(
        &self,
        filter: &EquipmentFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<Equipment>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<Equipment>, RepoError>> + Send;

    fn create(
        &self,
        content: EquipmentContent,
        user_id: Uuid,
    ) -> impl Future<Output = Write> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        content: EquipmentContent,
        user_id: Uuid,
    ) -> impl Future<Output = Write> + Send;

    fn logs(
        &self,
        id: Uuid,
        kind: Option<EquipmentLogKind>,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<EquipmentLog>, RepoError>> + Send;

    fn add_log(
        &self,
        id: Uuid,
        log: NewEquipmentLog,
        user_id: Uuid,
    ) -> impl Future<Output = Write> + Send;

    fn check_log(
        &self,
        id: Uuid,
        log_id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Write> + Send;
}
