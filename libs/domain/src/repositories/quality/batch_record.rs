use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::Refusable;
use crate::{
    entities::quality::{
        DocStatus,
        batch_record::{BatchRecord, BatchRecordDetail, BatchStepPlan},
    },
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

#[derive(Debug, Clone, Default)]
pub struct BatchRecordFilter {
    pub q: Option<String>,
    pub order_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub status: Option<DocStatus>,
}

#[derive(Debug, Clone, Default)]
pub struct StepResult {
    pub value: Option<Decimal>,
    pub observed: Option<String>,
    pub passed: Option<bool>,
    pub equipment: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub correction_reason: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BatchRecordNotes {
    pub notes: Option<String>,
    pub yield_notes: Option<String>,
}

pub trait BatchRecordRepo: Send + Sync {
    fn plan(
        &self,
        bom_id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<BatchStepPlan>>, RepoError>> + Send;

    fn replace_plan(
        &self,
        bom_id: Uuid,
        revision: i32,
        steps: Vec<BatchStepPlan>,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<Vec<BatchStepPlan>>, RepoError>> + Send;

    fn list(
        &self,
        filter: &BatchRecordFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<BatchRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<BatchRecordDetail>, RepoError>> + Send;

    fn create(
        &self,
        order_id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        notes: BatchRecordNotes,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;

    fn add_step(
        &self,
        id: Uuid,
        step: BatchStepPlan,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;

    fn remove_step(
        &self,
        id: Uuid,
        step_id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;

    fn record_step(
        &self,
        id: Uuid,
        step_id: Uuid,
        result: StepResult,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;

    fn check_step(
        &self,
        id: Uuid,
        step_id: Uuid,
        done_at: DateTime<Utc>,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;

    fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;

    fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;

    fn reject(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<BatchRecordDetail>, RepoError>> + Send;
}
