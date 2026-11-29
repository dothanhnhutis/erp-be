use application::notifications::{notification_email, notification_url};
use domain::{mail::Mailer, outbox::NotificationEmailJob};

use super::{JobContext, JobError};

/// Gửi email thông báo cho từng người nhận còn chờ (user ACTIVE, đang bật email cho loại này).
/// Gửi xong ai đánh dấu người đó → lỗi SMTP giữa chừng, lần chạy lại chỉ gửi người còn lại.
pub async fn handle(ctx: &JobContext, job: NotificationEmailJob) -> Result<(), JobError> {
    let Some(pending) = ctx
        .notifications
        .pending_emails(job.notification_id)
        .await?
    else {
        tracing::info!(id = %job.notification_id, "bỏ qua email: thông báo không còn");
        return Ok(());
    };
    let n = &pending.notification;
    let url = n
        .entity
        .map(|(entity, id)| notification_url(&ctx.web_app_url, &entity.web_path(id)));
    for to in &pending.recipients {
        let message = notification_email(
            &to.email,
            to.username.as_deref(),
            &n.title,
            &n.body,
            url.as_deref(),
        );
        ctx.mailer.send(&message).await?;
        ctx.notifications
            .mark_emailed(job.notification_id, to.user_id)
            .await?;
    }
    tracing::info!(
        id = %job.notification_id,
        sent = pending.recipients.len(),
        "đã gửi email thông báo"
    );
    Ok(())
}
