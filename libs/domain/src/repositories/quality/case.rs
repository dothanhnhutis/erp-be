use uuid::Uuid;

use super::Refusable;
use crate::{
    entities::quality::case::{Case, CaseDetail, QualityCase},
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};

pub type CaseWrite<B> = Result<Refusable<CaseDetail<B>>, RepoError>;

pub trait CaseRepo<C: QualityCase>: Send + Sync {
    fn list(
        &self,
        filter: &C::Filter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<Case<C::Body>>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<CaseDetail<C::Body>>, RepoError>> + Send;

    fn create(
        &self,
        content: C::Content,
        user_id: Uuid,
    ) -> impl Future<Output = CaseWrite<C::Body>> + Send;

    fn update(
        &self,
        id: Uuid,
        revision: i32,
        content: C::Content,
        user_id: Uuid,
    ) -> impl Future<Output = CaseWrite<C::Body>> + Send;

    fn submit(&self, id: Uuid, user_id: Uuid) -> impl Future<Output = CaseWrite<C::Body>> + Send;

    fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
    ) -> impl Future<Output = CaseWrite<C::Body>> + Send;

    fn reject(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> impl Future<Output = CaseWrite<C::Body>> + Send;

    fn cancel(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> impl Future<Output = CaseWrite<C::Body>> + Send;
}
