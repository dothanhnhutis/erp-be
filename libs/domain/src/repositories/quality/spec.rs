use uuid::Uuid;

use super::Refusable;
use crate::{
    entities::quality::spec::{Criterion, SpecDetail, SpecRecord, SpecStatus},
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

#[derive(Debug, Clone, Default)]
pub struct SpecFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub status: Option<SpecStatus>,
    pub submitted: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct SpecContent {
    pub sampling: Option<String>,
    pub notes: Option<String>,
    pub criteria: Vec<Criterion>,
}

pub trait SpecRepo: Send + Sync {
    fn list(
        &self,
        filter: &SpecFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<SpecRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<SpecDetail>, RepoError>> + Send;

    fn create(
        &self,
        item_id: Uuid,
        content: SpecContent,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<SpecDetail>, RepoError>> + Send;

    fn copy(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<SpecDetail>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        content: SpecContent,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<SpecDetail>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<()>, RepoError>> + Send;

    fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<SpecDetail>, RepoError>> + Send;

    fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<SpecDetail>, RepoError>> + Send;

    fn reject(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<SpecDetail>, RepoError>> + Send;

    fn obsolete(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Refusable<SpecDetail>, RepoError>> + Send;
}
