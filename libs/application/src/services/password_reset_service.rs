use chrono::{Duration, Utc};
use domain::{
    entities::{
        password_token::PasswordTokenKind,
        user::{User, UserStatus},
    },
    outbox::OutboxMessage,
    repositories::{EmailThrottle, PasswordTokenRepo, UserEmailEnqueue, UserRepo},
};
use uuid::Uuid;

use crate::{
    dto::password_reset::{
        INVALID_RESET_LINK, PasswordResetInfoRequest, PasswordResetInfoResponse,
        ResetPasswordRequest,
    },
    errors::AppError,
    jobs::{ActivationEmailJob, PasswordChangedEmailJob, PasswordResetEmailJob},
    security::{
        password::hash_password,
        tokens::{hash_secret, new_secret_token},
    },
    services::IssuedPasswordToken,
};

/// Email do người lạ kích hoạt (quên mật khẩu): 60 giây giữa 2 lần và tối đa 5 lần / 24 giờ
/// cho mỗi user, tính riêng theo topic → không dùng được endpoint để spam hộp mail người khác.
pub const SELF_SERVICE_EMAIL_THROTTLE: EmailThrottle = EmailThrottle {
    min_interval_secs: 60,
    max_per_day: Some(5),
};

/// Đặt lại mật khẩu thành công: các phiên vừa bị thu hồi trong DB, để tầng gọi xoá cache.
#[derive(Debug)]
pub struct PasswordResetDone {
    pub user_id: Uuid,
    pub revoked_session_ids: Vec<Uuid>,
}

/// Quên mật khẩu / đặt lại mật khẩu.
///
/// Không phụ thuộc cache phiên (worker không có Redis): `reset` trả id phiên đã thu hồi,
/// API gọi `AuthService::evict_sessions` để chặn access token đang dùng.
pub struct PasswordResetService<UR, TR>
where
    UR: UserRepo,
    TR: PasswordTokenRepo,
{
    user_repo: UR,
    token_repo: TR,
}

impl<UR, TR> PasswordResetService<UR, TR>
where
    UR: UserRepo,
    TR: PasswordTokenRepo,
{
    pub fn new(user_repo: UR, token_repo: TR) -> Self {
        Self {
            user_repo,
            token_repo,
        }
    }

    /// (api, chạy nền) User quên mật khẩu nhập email.
    ///
    /// Kết quả không bao giờ tới client (API luôn trả 202) → không lộ email nào có tài khoản:
    /// - ACTIVE → xếp email đặt lại mật khẩu;
    /// - PENDING_PASSWORD → xếp lại email kích hoạt (user chưa biết mình chưa kích hoạt);
    /// - DEACTIVATED / không tồn tại / bị throttle → không làm gì.
    pub async fn request(&self, email: &str) -> Result<(), AppError> {
        let email = email.trim().to_lowercase();
        let Some(user) = self.user_repo.find_by_email(&email).await? else {
            return Ok(());
        };

        let outbox: OutboxMessage = match user.status {
            UserStatus::Active => PasswordResetEmailJob { user_id: user.id }.to_outbox()?,
            UserStatus::PendingPassword => ActivationEmailJob { user_id: user.id }.to_outbox()?,
            UserStatus::Deactivated => {
                tracing::debug!(user_id = %user.id, "quên mật khẩu: tài khoản bị vô hiệu hoá, bỏ qua");
                return Ok(());
            }
        };
        let topic = outbox.topic;

        // Thao tác tự phục vụ → audit ghi chính user (outbox không được audit, nhưng giữ nhất quán).
        let outcome = self
            .user_repo
            .enqueue_user_email(
                user.id,
                user.status,
                &user.id.to_string(),
                outbox,
                SELF_SERVICE_EMAIL_THROTTLE,
            )
            .await?;
        match outcome {
            UserEmailEnqueue::Enqueued => {
                tracing::info!(user_id = %user.id, topic, "quên mật khẩu: đã xếp email");
            }
            other => {
                tracing::debug!(user_id = %user.id, topic, ?other, "quên mật khẩu: không xếp email");
            }
        }
        Ok(())
    }

    /// (worker) Sinh token đặt lại mật khẩu cho user ACTIVE.
    /// `None` nếu user không còn tồn tại / không còn ACTIVE → bỏ qua, không gửi mail.
    pub async fn issue_token(
        &self,
        user_id: Uuid,
        ttl: Duration,
    ) -> Result<Option<IssuedPasswordToken>, AppError> {
        let Some(user) = self.user_repo.find_by_id(user_id).await? else {
            return Ok(None);
        };
        if user.status != UserStatus::Active {
            return Ok(None);
        }

        let token = new_secret_token();
        let expires_at = Utc::now() + ttl;
        if !self
            .token_repo
            .issue(
                PasswordTokenKind::ResetPassword,
                user_id,
                &token.hash,
                expires_at,
            )
            .await?
        {
            return Ok(None);
        }

        Ok(Some(IssuedPasswordToken {
            user,
            raw_token: token.raw,
            expires_at,
        }))
    }

    /// (worker) Người nhận email "đã đổi mật khẩu". `None` nếu user đã bị xoá.
    pub async fn notice_recipient(&self, user_id: Uuid) -> Result<Option<User>, AppError> {
        Ok(self.user_repo.find_by_id(user_id).await?)
    }

    /// (api) Trang đặt lại mật khẩu hỏi trước: link còn dùng được không + email để hiển thị.
    pub async fn inspect(
        &self,
        req: PasswordResetInfoRequest,
    ) -> Result<PasswordResetInfoResponse, AppError> {
        let user = self.user_by_token(&hash_secret(req.token.trim())).await?;
        Ok(PasswordResetInfoResponse { email: user.email })
    }

    /// (api) Đặt mật khẩu mới bằng token trong email. Trong một transaction: đổi mật khẩu,
    /// vô hiệu mọi link đặt lại khác, đăng xuất mọi thiết bị, xếp email báo đã đổi mật khẩu.
    pub async fn reset(&self, req: ResetPasswordRequest) -> Result<PasswordResetDone, AppError> {
        let token_hash = hash_secret(req.token.trim());

        // Kiểm tra rẻ trước: token sai thì không tốn CPU hash argon2.
        let user = self.user_by_token(&token_hash).await?;

        let password = req.password;
        let password_hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|e| AppError::Internal(format!("tác vụ hash mật khẩu lỗi: {e}")))??;

        let outbox = PasswordChangedEmailJob {
            user_id: user.id,
            changed_at: Utc::now(),
        }
        .to_outbox()?;

        // Kiểm tra lại trong transaction (token có thể vừa bị dùng bởi request song song).
        let Some(revoked_session_ids) = self
            .token_repo
            .reset_password_with_token(&token_hash, user.id, &password_hash, outbox)
            .await?
        else {
            return Err(AppError::Validation(INVALID_RESET_LINK.into()));
        };

        tracing::info!(
            user_id = %user.id,
            revoked_sessions = revoked_session_ids.len(),
            "đã đặt lại mật khẩu"
        );
        Ok(PasswordResetDone {
            user_id: user.id,
            revoked_session_ids,
        })
    }

    async fn user_by_token(&self, token_hash: &str) -> Result<User, AppError> {
        self.token_repo
            .find_user_by_token(PasswordTokenKind::ResetPassword, token_hash)
            .await?
            .ok_or_else(|| AppError::Validation(INVALID_RESET_LINK.into()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::DateTime;
    use domain::{
        entities::user::NewPendingUser,
        repositories::RepoError,
    };

    use super::*;
    use crate::jobs::topics;

    fn user(status: UserStatus) -> User {
        let now = Utc::now();
        User {
            id: Uuid::now_v7(),
            email: "a@erp.vn".into(),
            password_hash: None,
            username: Some("A".into()),
            status,
            deactivated_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// `existing`: user mà `find_by_email` / `find_by_id` trả về.
    /// `outcome`: kết quả `enqueue_user_email` (None = Enqueued).
    /// (user_id, expected, actor, outbox, throttle) của một lần gọi `enqueue_user_email`.
    type EnqueueCall = (Uuid, UserStatus, String, OutboxMessage, EmailThrottle);

    #[derive(Default)]
    struct Users {
        existing: Option<User>,
        outcome: Option<UserEmailEnqueue>,
        looked_up: Mutex<Vec<String>>,
        enqueued: Mutex<Vec<EnqueueCall>>,
    }

    impl UserRepo for Users {
        async fn find_by_email(&self, email: &str) -> Result<Option<User>, RepoError> {
            self.looked_up.lock().unwrap().push(email.to_owned());
            Ok(self.existing.clone())
        }
        async fn find_by_id(&self, _: Uuid) -> Result<Option<User>, RepoError> {
            Ok(self.existing.clone())
        }
        async fn create_pending(
            &self,
            _: NewPendingUser,
            _: &str,
            _: OutboxMessage,
        ) -> Result<User, RepoError> {
            unreachable!()
        }
        async fn enqueue_user_email(
            &self,
            user_id: Uuid,
            expected: UserStatus,
            actor: &str,
            outbox: OutboxMessage,
            throttle: EmailThrottle,
        ) -> Result<UserEmailEnqueue, RepoError> {
            self.enqueued
                .lock()
                .unwrap()
                .push((user_id, expected, actor.to_owned(), outbox, throttle));
            Ok(self.outcome.unwrap_or(UserEmailEnqueue::Enqueued))
        }
    }

    /// `holder`: user mà token reset trỏ tới (None = token sai/hết hạn).
    /// `revoked`: id phiên repo trả về khi đặt lại thành công.
    #[derive(Default)]
    struct Tokens {
        holder: Option<User>,
        revoked: Vec<Uuid>,
        reset_with: Mutex<Option<(Uuid, OutboxMessage)>>,
    }

    impl PasswordTokenRepo for Tokens {
        async fn issue(
            &self,
            kind: PasswordTokenKind,
            _: Uuid,
            _: &str,
            _: DateTime<Utc>,
        ) -> Result<bool, RepoError> {
            assert_eq!(kind, PasswordTokenKind::ResetPassword);
            Ok(true)
        }
        async fn find_user_by_token(
            &self,
            kind: PasswordTokenKind,
            _: &str,
        ) -> Result<Option<User>, RepoError> {
            assert_eq!(kind, PasswordTokenKind::ResetPassword);
            Ok(self.holder.clone())
        }
        async fn activate_with_init_token(&self, _: &str, _: &str, _: &str) -> Result<bool, RepoError> {
            unreachable!()
        }
        async fn reset_password_with_token(
            &self,
            _: &str,
            user_id: Uuid,
            _: &str,
            outbox: OutboxMessage,
        ) -> Result<Option<Vec<Uuid>>, RepoError> {
            *self.reset_with.lock().unwrap() = Some((user_id, outbox));
            Ok(self.holder.as_ref().map(|_| self.revoked.clone()))
        }
    }

    fn service_with(users: Users, tokens: Tokens) -> PasswordResetService<Users, Tokens> {
        PasswordResetService::new(users, tokens)
    }

    fn users(existing: Option<User>) -> Users {
        Users {
            existing,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn request_for_unknown_or_deactivated_email_queues_nothing() {
        for existing in [None, Some(user(UserStatus::Deactivated))] {
            let service = service_with(users(existing), Tokens::default());
            service.request("a@erp.vn").await.unwrap();
            assert!(service.user_repo.enqueued.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn request_queues_reset_for_active_and_activation_for_pending() {
        let cases = [
            (UserStatus::Active, topics::EMAIL_PASSWORD_RESET),
            (UserStatus::PendingPassword, topics::EMAIL_ACTIVATION),
        ];
        for (status, topic) in cases {
            let target = user(status);
            let service = service_with(users(Some(target.clone())), Tokens::default());
            service.request("  A@ERP.vn ").await.unwrap();

            assert_eq!(*service.user_repo.looked_up.lock().unwrap(), ["a@erp.vn"]);
            let enqueued = service.user_repo.enqueued.lock().unwrap();
            let (user_id, expected, actor, outbox, throttle) = &enqueued[0];
            assert_eq!(*user_id, target.id);
            assert_eq!(*expected, status);
            assert_eq!(actor, &target.id.to_string());
            assert_eq!(*throttle, SELF_SERVICE_EMAIL_THROTTLE);
            assert_eq!(outbox.topic, topic);
            let payload: serde_json::Value = serde_json::from_str(&outbox.payload).unwrap();
            assert_eq!(payload["user_id"], target.id.to_string());
        }
    }

    #[tokio::test]
    async fn throttled_request_is_silently_ok() {
        let service = service_with(
            Users {
                existing: Some(user(UserStatus::Active)),
                outcome: Some(UserEmailEnqueue::TooSoon {
                    retry_after_secs: 30,
                }),
                ..Default::default()
            },
            Tokens::default(),
        );
        assert!(service.request("a@erp.vn").await.is_ok());
    }

    fn reset_req() -> ResetPasswordRequest {
        ResetPasswordRequest {
            token: "tok".into(),
            password: "NewPass@123".into(),
        }
    }

    #[tokio::test]
    async fn invalid_token_is_rejected_before_hashing() {
        let service = service_with(Users::default(), Tokens::default());
        let err = service.reset(reset_req()).await.unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == INVALID_RESET_LINK), "{err:?}");
        assert!(service.token_repo.reset_with.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn reset_returns_revoked_sessions_and_queues_changed_email() {
        let holder = user(UserStatus::Active);
        let sessions = vec![Uuid::now_v7(), Uuid::now_v7()];
        let service = service_with(
            Users::default(),
            Tokens {
                holder: Some(holder.clone()),
                revoked: sessions.clone(),
                ..Default::default()
            },
        );

        let done = service.reset(reset_req()).await.unwrap();
        assert_eq!(done.user_id, holder.id);
        assert_eq!(done.revoked_session_ids, sessions);

        let (user_id, outbox) = service.token_repo.reset_with.lock().unwrap().clone().unwrap();
        assert_eq!(user_id, holder.id);
        assert_eq!(outbox.topic, topics::EMAIL_PASSWORD_CHANGED);
        let job: PasswordChangedEmailJob = serde_json::from_str(&outbox.payload).unwrap();
        assert_eq!(job.user_id, holder.id);
    }

    #[tokio::test]
    async fn inspect_returns_email_or_invalid_link() {
        let service = service_with(
            Users::default(),
            Tokens {
                holder: Some(user(UserStatus::Active)),
                ..Default::default()
            },
        );
        let info = service
            .inspect(PasswordResetInfoRequest { token: "tok".into() })
            .await
            .unwrap();
        assert_eq!(info.email, "a@erp.vn");

        let service = service_with(Users::default(), Tokens::default());
        let err = service
            .inspect(PasswordResetInfoRequest { token: "tok".into() })
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == INVALID_RESET_LINK), "{err:?}");
    }

    #[tokio::test]
    async fn issue_token_only_for_active_user() {
        for (status, issued) in [
            (UserStatus::Active, true),
            (UserStatus::PendingPassword, false),
            (UserStatus::Deactivated, false),
        ] {
            let service = service_with(users(Some(user(status))), Tokens::default());
            let got = service
                .issue_token(Uuid::now_v7(), Duration::minutes(30))
                .await
                .unwrap();
            assert_eq!(got.is_some(), issued, "{status:?}");
        }
    }
}
