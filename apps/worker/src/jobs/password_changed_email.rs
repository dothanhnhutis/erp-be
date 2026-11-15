use application::{jobs::PasswordChangedEmailJob, notifications::password_changed_email};
use domain::mail::Mailer;

use super::{JobContext, JobError};

/// Báo cho chủ tài khoản mật khẩu vừa được đổi (giờ lấy từ payload, không phải lúc gửi).
/// User đã bị xoá → bỏ qua (ack).
pub async fn handle(ctx: &JobContext, job: PasswordChangedEmailJob) -> Result<(), JobError> {
    let Some(user) = ctx.password_reset.notice_recipient(job.user_id).await? else {
        tracing::info!(user_id = %job.user_id, "bỏ qua email báo đổi mật khẩu: user không còn tồn tại");
        return Ok(());
    };

    let message = password_changed_email(&user.email, job.changed_at);
    ctx.mailer.send(&message).await?;

    tracing::info!(user_id = %job.user_id, "đã gửi email báo đổi mật khẩu");
    Ok(())
}
