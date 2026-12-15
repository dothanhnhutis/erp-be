use application::{
    jobs::ActivationEmailJob,
    notifications::{activation_email, activation_url},
};
use domain::mail::Mailer;

use super::{JobContext, JobError};

pub async fn handle(ctx: &JobContext, job: ActivationEmailJob) -> Result<(), JobError> {
    let Some(issued) = ctx
        .activation
        .issue_token(job.user_id, ctx.activation_ttl)
        .await?
    else {
        tracing::info!(user_id = %job.user_id, "bỏ qua email kích hoạt: user không còn chờ kích hoạt");
        return Ok(());
    };

    let url = activation_url(&ctx.web_app_url, &issued.raw_token);
    let message = activation_email(&issued.user.email, &url, ctx.activation_ttl.num_hours());
    ctx.mailer.send(&message).await?;

    tracing::info!(
        user_id = %job.user_id,
        expires_at = %issued.expires_at,
        "đã gửi email kích hoạt"
    );
    Ok(())
}
