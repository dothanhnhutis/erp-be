use domain::{outbox::DeletePublicObjectsJob, storage::ObjectStorage};

use super::{JobContext, JobError};

/// Xoá object khỏi bucket public (avatar cũ, avatar của user bị xoá). Object không còn → vẫn
/// thành công; storage lỗi → thử lại (lỗi tạm thời).
pub async fn handle(ctx: &JobContext, job: DeletePublicObjectsJob) -> Result<(), JobError> {
    ctx.storage
        .delete_public(&job.keys)
        .await
        .map_err(|e| JobError::Transient(e.to_string()))?;
    tracing::info!(keys = ?job.keys, "đã xoá file khỏi bucket public");
    Ok(())
}
