use application::{
    jobs::PasswordResetEmailJob,
    notifications::{password_reset_email, password_reset_url},
};
use domain::mail::Mailer;

use super::{JobContext, JobError};

pub async fn handle(ctx: &JobContext, job: PasswordResetEmailJob) -> Result<(), JobError> {
    let Some(issued) = ctx
        .password_reset
        .issue_token(job.user_id, ctx.password_reset_ttl)
        .await?
    else {
        tracing::info!(user_id = %job.user_id, "bỏ qua email đặt lại mật khẩu: user không còn ACTIVE");
        return Ok(());
    };

    let url = password_reset_url(&ctx.web_app_url, &issued.raw_token);
    let message = password_reset_email(
        &issued.user.email,
        &url,
        ctx.password_reset_ttl.num_minutes(),
    );
    ctx.mailer.send(&message).await?;

    tracing::info!(
        user_id = %job.user_id,
        expires_at = %issued.expires_at,
        "đã gửi email đặt lại mật khẩu"
    );
    Ok(())
}
