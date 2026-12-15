use domain::{
    outbox::{DeletePrivateObjectsJob, DeletePublicObjectsJob},
    storage::ObjectStorage,
};

use super::{JobContext, JobError};

pub async fn handle(ctx: &JobContext, job: DeletePublicObjectsJob) -> Result<(), JobError> {
    ctx.storage
        .delete_public(&job.keys)
        .await
        .map_err(|e| JobError::Transient(e.to_string()))?;
    tracing::info!(keys = ?job.keys, "đã xoá file khỏi bucket public");
    Ok(())
}

pub async fn handle_private(
    ctx: &JobContext,
    job: DeletePrivateObjectsJob,
) -> Result<(), JobError> {
    ctx.storage
        .delete_private(&job.keys)
        .await
        .map_err(|e| JobError::Transient(e.to_string()))?;
    tracing::info!(keys = ?job.keys, "đã xoá file khỏi bucket private");
    Ok(())
}
