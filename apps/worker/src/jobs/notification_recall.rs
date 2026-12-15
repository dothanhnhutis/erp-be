use domain::outbox::RecallNotificationsJob;

use super::{JobContext, JobError};

pub async fn handle(ctx: &JobContext, job: RecallNotificationsJob) -> Result<(), JobError> {
    let users = ctx.notifications.recall(&job).await?;
    tracing::info!(
        entity_type = job.entity_type.as_str(),
        entity_id = %job.entity_id,
        users,
        "đã thu hồi thông báo của chứng từ bị huỷ"
    );
    Ok(())
}
