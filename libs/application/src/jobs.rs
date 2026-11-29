//! Hợp đồng message giữa API (ghi outbox) và erp-worker (consume).
//! Đổi cấu trúc message = phải tương thích ngược với message đang nằm trong outbox/queue.

use chrono::{DateTime, Utc};
use domain::outbox::OutboxMessage;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::AppError;

/// Routing key RabbitMQ = tên queue của job.
pub mod topics {
    pub const EMAIL_ACTIVATION: &str = "email.activation";
    pub const EMAIL_PASSWORD_RESET: &str = "email.password_reset";
    pub const EMAIL_PASSWORD_CHANGED: &str = "email.password_changed";
    /// Xoá file khỏi bucket public (`domain::outbox::DeletePublicObjectsJob`).
    pub use domain::outbox::STORAGE_DELETE_PUBLIC;
    /// Xoá file khỏi bucket private (`domain::outbox::DeletePrivateObjectsJob`).
    pub use domain::outbox::STORAGE_DELETE_PRIVATE;

    /// Gửi email cho người nhận của một thông báo (`domain::outbox::NotificationEmailJob`).
    pub use domain::outbox::EMAIL_NOTIFICATION;
    /// Tạo thông báo trong app (`domain::outbox::CreateNotificationJob`).
    pub use domain::outbox::NOTIFICATION_CREATE;

    /// Mọi topic worker phải khai báo queue và consume.
    pub const ALL: &[&str] = &[
        EMAIL_ACTIVATION,
        EMAIL_PASSWORD_RESET,
        EMAIL_PASSWORD_CHANGED,
        STORAGE_DELETE_PUBLIC,
        STORAGE_DELETE_PRIVATE,
        NOTIFICATION_CREATE,
        EMAIL_NOTIFICATION,
    ];
}

fn to_outbox<T: Serialize>(topic: &'static str, job: &T) -> Result<OutboxMessage, AppError> {
    Ok(OutboxMessage {
        topic,
        payload: serde_json::to_string(job)
            .map_err(|e| AppError::Internal(format!("serialize job {topic}: {e}")))?,
    })
}

/// Gửi email kích hoạt cho user PENDING_PASSWORD.
/// Chỉ mang `user_id`: worker tự sinh token ngay trước khi gửi → không có secret trong outbox/queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivationEmailJob {
    pub user_id: Uuid,
}

impl ActivationEmailJob {
    pub fn to_outbox(&self) -> Result<OutboxMessage, AppError> {
        to_outbox(topics::EMAIL_ACTIVATION, self)
    }
}

/// Gửi link đặt lại mật khẩu cho user ACTIVE (quên mật khẩu).
/// Như email kích hoạt: chỉ mang `user_id`, worker tự sinh token ngay trước khi gửi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordResetEmailJob {
    pub user_id: Uuid,
}

impl PasswordResetEmailJob {
    pub fn to_outbox(&self) -> Result<OutboxMessage, AppError> {
        to_outbox(topics::EMAIL_PASSWORD_RESET, self)
    }
}

/// Báo cho chủ tài khoản: mật khẩu vừa được đổi lúc `changed_at`.
/// Mang thời điểm trong payload để mail gửi lại (retry) vẫn đúng giờ đổi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordChangedEmailJob {
    pub user_id: Uuid,
    pub changed_at: DateTime<Utc>,
}

impl PasswordChangedEmailJob {
    pub fn to_outbox(&self) -> Result<OutboxMessage, AppError> {
        to_outbox(topics::EMAIL_PASSWORD_CHANGED, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_job_roundtrip() {
        let job = ActivationEmailJob {
            user_id: Uuid::now_v7(),
        };
        let msg = job.to_outbox().unwrap();
        assert_eq!(msg.topic, topics::EMAIL_ACTIVATION);
        let back: ActivationEmailJob = serde_json::from_str(&msg.payload).unwrap();
        assert_eq!(back, job);
    }

    #[test]
    fn password_jobs_roundtrip() {
        let reset = PasswordResetEmailJob {
            user_id: Uuid::now_v7(),
        };
        let msg = reset.to_outbox().unwrap();
        assert_eq!(msg.topic, topics::EMAIL_PASSWORD_RESET);
        assert_eq!(
            serde_json::from_str::<PasswordResetEmailJob>(&msg.payload).unwrap(),
            reset
        );

        let changed = PasswordChangedEmailJob {
            user_id: Uuid::now_v7(),
            changed_at: Utc::now(),
        };
        let msg = changed.to_outbox().unwrap();
        assert_eq!(msg.topic, topics::EMAIL_PASSWORD_CHANGED);
        assert_eq!(
            serde_json::from_str::<PasswordChangedEmailJob>(&msg.payload).unwrap(),
            changed
        );
    }
}
