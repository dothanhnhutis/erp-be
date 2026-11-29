use application::services::notification::Dispatched;
use domain::outbox::CreateNotificationJob;

use super::{JobContext, JobError};

/// Dựng nội dung, chốt người nhận, xếp email rồi publish lên Redis cho các instance API.
/// Chạy lại an toàn: thông báo đã có thì chỉ publish lại (API / erp-web bỏ trùng theo id).
pub async fn handle(ctx: &JobContext, job: CreateNotificationJob) -> Result<(), JobError> {
    let outcome = ctx.notifications.create(&job).await?;
    match outcome {
        Dispatched::Created {
            recipients,
            email_queued,
        } => tracing::info!(
            id = %job.id,
            kind = job.kind.as_str(),
            recipients,
            email_queued,
            "đã tạo thông báo"
        ),
        Dispatched::AlreadyExists => {
            tracing::info!(id = %job.id, "thông báo đã có (job chạy lại), đã publish lại");
        }
        Dispatched::NoRecipients => {
            tracing::info!(id = %job.id, kind = job.kind.as_str(), "bỏ qua thông báo: không có người nhận");
        }
        Dispatched::Skipped => tracing::info!(
            id = %job.id,
            kind = job.kind.as_str(),
            entity_id = %job.entity_id,
            "bỏ qua thông báo: chứng từ không còn cần báo"
        ),
    }
    Ok(())
}
