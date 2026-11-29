//! Handler cho từng loại job. Thêm job mới:
//! 1. thêm topic + struct message ở `application::jobs` (topic vào `topics::ALL`)
//! 2. thêm module handler ở đây và một nhánh trong [`dispatch`].

pub mod activation_email;
pub mod notification_create;
pub mod notification_email;
pub mod password_changed_email;
pub mod password_reset_email;
pub mod storage_delete;

use application::{
    errors::AppError,
    jobs::topics,
    services::{
        activation_service::ActivationService, notification::NotificationDispatcher,
        password_reset_service::PasswordResetService,
    },
};
use domain::mail::MailError;
use infrastructure::{
    mail::AnyMailer,
    messaging::notification_bus::RedisNotificationPublisher,
    repositories::{
        notification::PgNotificationRepo, password_token_repo::PgPasswordTokenRepo,
        user_repo::PgUserRepo,
    },
    storage::s3::S3Storage,
};
use serde::de::DeserializeOwned;

/// Phụ thuộc dùng chung cho các handler.
pub struct JobContext {
    pub activation: ActivationService<PgUserRepo, PgPasswordTokenRepo>,
    pub password_reset: PasswordResetService<PgUserRepo, PgPasswordTokenRepo>,
    pub notifications: NotificationDispatcher<PgNotificationRepo, RedisNotificationPublisher>,
    pub mailer: AnyMailer,
    pub storage: S3Storage,
    pub web_app_url: String,
    pub activation_ttl: chrono::Duration,
    pub password_reset_ttl: chrono::Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    /// Thử lại có thể thành công (DB/SMTP tạm lỗi).
    #[error("lỗi tạm thời: {0}")]
    Transient(String),
    /// Thử lại cũng vô ích → DLQ.
    #[error("lỗi vĩnh viễn: {0}")]
    Permanent(String),
}

impl From<AppError> for JobError {
    fn from(e: AppError) -> Self {
        match e {
            // Lỗi hệ thống (DB mất kết nối...) thường là tạm thời.
            AppError::Internal(m) => JobError::Transient(m),
            other => JobError::Permanent(other.to_string()),
        }
    }
}

impl From<MailError> for JobError {
    fn from(e: MailError) -> Self {
        match e {
            MailError::Transient(m) => JobError::Transient(m),
            MailError::Permanent(m) => JobError::Permanent(m),
        }
    }
}

pub async fn dispatch(ctx: &JobContext, queue: &str, payload: &[u8]) -> Result<(), JobError> {
    match queue {
        topics::EMAIL_ACTIVATION => activation_email::handle(ctx, parse(payload)?).await,
        topics::EMAIL_PASSWORD_RESET => password_reset_email::handle(ctx, parse(payload)?).await,
        topics::EMAIL_PASSWORD_CHANGED => {
            password_changed_email::handle(ctx, parse(payload)?).await
        }
        topics::STORAGE_DELETE_PUBLIC => storage_delete::handle(ctx, parse(payload)?).await,
        topics::STORAGE_DELETE_PRIVATE => {
            storage_delete::handle_private(ctx, parse(payload)?).await
        }
        topics::NOTIFICATION_CREATE => notification_create::handle(ctx, parse(payload)?).await,
        topics::EMAIL_NOTIFICATION => notification_email::handle(ctx, parse(payload)?).await,
        other => Err(JobError::Permanent(format!(
            "không có handler cho queue {other}"
        ))),
    }
}

fn parse<T: DeserializeOwned>(payload: &[u8]) -> Result<T, JobError> {
    serde_json::from_slice(payload)
        .map_err(|e| JobError::Permanent(format!("payload không hợp lệ: {e}")))
}
