use uuid::Uuid;

use crate::{
    entities::operation_mode::{GmpReadiness, OperationMode, OperationModeChange},
    repositories::RepoError,
};

pub trait OperationModeRepo: Send + Sync {
    fn current(&self) -> impl Future<Output = Result<OperationMode, RepoError>> + Send;

    fn history(&self) -> impl Future<Output = Result<Vec<OperationModeChange>, RepoError>> + Send;

    fn readiness(&self) -> impl Future<Output = Result<GmpReadiness, RepoError>> + Send;

    fn change(
        &self,
        mode: OperationMode,
        reason: String,
        user_id: Uuid,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}
