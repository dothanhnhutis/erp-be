use chrono::{Duration, Utc};
use domain::{
    entities::{
        password_token::PasswordTokenKind,
        user::{User, UserStatus},
    },
    repositories::{PasswordTokenRepo, UserRepo},
};
use uuid::Uuid;

use crate::{
    dto::user::{
        ActivateAccountRequest, ActivationInfoRequest, ActivationInfoResponse,
        normalize_display_name,
    },
    errors::AppError,
    security::{
        password::hash_password,
        tokens::{hash_secret, new_secret_token},
    },
    services::IssuedPasswordToken,
};

pub const INVALID_ACTIVATION_LINK: &str = "Liên kết kích hoạt không hợp lệ hoặc đã hết hạn";
pub const DISPLAY_NAME_REQUIRED: &str = "Vui lòng nhập tên hiển thị";

pub struct ActivationService<UR, TR>
where
    UR: UserRepo,
    TR: PasswordTokenRepo,
{
    user_repo: UR,
    token_repo: TR,
}

impl<UR, TR> ActivationService<UR, TR>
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

    /// (worker) Sinh token INIT mới cho user đang chờ kích hoạt.
    /// `None` nếu user không còn tồn tại / đã kích hoạt → bỏ qua, không gửi mail.
    /// Gọi lại nhiều lần (retry) tạo nhiều token cùng hợp lệ; kích hoạt sẽ vô hiệu tất cả.
    pub async fn issue_token(
        &self,
        user_id: Uuid,
        ttl: Duration,
    ) -> Result<Option<IssuedPasswordToken>, AppError> {
        let Some(user) = self.user_repo.find_by_id(user_id).await? else {
            return Ok(None);
        };
        if user.status != UserStatus::PendingPassword {
            return Ok(None);
        }

        let token = new_secret_token();
        let expires_at = Utc::now() + ttl;
        if !self
            .token_repo
            .issue(PasswordTokenKind::Init, user_id, &token.hash, expires_at)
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

    /// (api) Trang kích hoạt hỏi trước: link còn dùng được không + email/tên để điền sẵn.
    pub async fn inspect(
        &self,
        req: ActivationInfoRequest,
    ) -> Result<ActivationInfoResponse, AppError> {
        let user = self.pending_user(&hash_secret(req.token.trim())).await?;
        Ok(ActivationInfoResponse {
            email: user.email,
            username: user.username,
        })
    }

    /// (api) Đặt mật khẩu + tên hiển thị bằng token trong email → user ACTIVE.
    /// Tên: lấy từ request; bỏ trống → giữ tên admin đã nhập; cả hai đều trống → 422
    /// (token chưa bị dùng, user nhập tên rồi gửi lại bằng chính link đó).
    pub async fn activate(&self, req: ActivateAccountRequest) -> Result<(), AppError> {
        let token_hash = hash_secret(req.token.trim());

        // Kiểm tra rẻ trước: token sai / thiếu tên thì không tốn CPU hash argon2.
        let user = self.pending_user(&token_hash).await?;
        let Some(username) = normalize_display_name(req.username).or(user.username) else {
            return Err(AppError::Validation(DISPLAY_NAME_REQUIRED.into()));
        };

        let password = req.password;
        let password_hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await
            .map_err(|e| AppError::Internal(format!("tác vụ hash mật khẩu lỗi: {e}")))??;

        // Kiểm tra lại trong transaction (token có thể vừa bị dùng bởi request song song).
        if self
            .token_repo
            .activate_with_init_token(&token_hash, &password_hash, &username)
            .await?
        {
            Ok(())
        } else {
            Err(AppError::Validation(INVALID_ACTIVATION_LINK.into()))
        }
    }

    async fn pending_user(&self, token_hash: &str) -> Result<User, AppError> {
        self.token_repo
            .find_user_by_token(PasswordTokenKind::Init, token_hash)
            .await?
            .ok_or_else(|| AppError::Validation(INVALID_ACTIVATION_LINK.into()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::DateTime;
    use domain::{
        entities::user::NewPendingUser,
        outbox::OutboxMessage,
        repositories::{EmailThrottle, RepoError, UserEmailEnqueue},
    };

    use super::*;

    struct NoUsers;

    impl UserRepo for NoUsers {
        async fn find_by_email(&self, _: &str) -> Result<Option<User>, RepoError> {
            Ok(None)
        }
        async fn find_by_id(&self, _: Uuid) -> Result<Option<User>, RepoError> {
            Ok(None)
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
            _: Uuid,
            _: UserStatus,
            _: &str,
            _: OutboxMessage,
            _: EmailThrottle,
        ) -> Result<UserEmailEnqueue, RepoError> {
            unreachable!()
        }
    }

    /// `pending`: user mà token trỏ tới (None = token sai/hết hạn).
    /// `activated_with`: tên đã truyền vào `activate_with_init_token` (None = chưa gọi).
    #[derive(Default)]
    struct Tokens {
        pending: Option<User>,
        activated_with: Mutex<Option<String>>,
    }

    impl Tokens {
        fn with_pending(admin_name: Option<&str>) -> Self {
            let now = Utc::now();
            Self {
                pending: Some(User {
                    id: Uuid::now_v7(),
                    email: "new@erp.vn".into(),
                    password_hash: None,
                    username: admin_name.map(str::to_owned),
                    status: UserStatus::PendingPassword,
                    deactivated_at: None,
                    created_at: now,
                    updated_at: now,
                }),
                ..Default::default()
            }
        }

        fn activated_with(&self) -> Option<String> {
            self.activated_with.lock().unwrap().clone()
        }
    }

    impl PasswordTokenRepo for Tokens {
        async fn issue(
            &self,
            _: PasswordTokenKind,
            _: Uuid,
            _: &str,
            _: DateTime<Utc>,
        ) -> Result<bool, RepoError> {
            Ok(true)
        }
        async fn find_user_by_token(
            &self,
            kind: PasswordTokenKind,
            _: &str,
        ) -> Result<Option<User>, RepoError> {
            assert_eq!(kind, PasswordTokenKind::Init);
            Ok(self.pending.clone())
        }
        async fn activate_with_init_token(
            &self,
            _: &str,
            _: &str,
            username: &str,
        ) -> Result<bool, RepoError> {
            *self.activated_with.lock().unwrap() = Some(username.to_owned());
            Ok(self.pending.is_some())
        }
        async fn reset_password_with_token(
            &self,
            _: &str,
            _: Uuid,
            _: &str,
            _: OutboxMessage,
        ) -> Result<Option<Vec<Uuid>>, RepoError> {
            unreachable!()
        }
    }

    fn req(username: Option<&str>) -> ActivateAccountRequest {
        ActivateAccountRequest {
            token: "tok".into(),
            password: "Password@123".into(),
            username: username.map(str::to_owned),
        }
    }

    fn is_validation(err: &AppError, msg: &str) -> bool {
        matches!(err, AppError::Validation(m) if m == msg)
    }

    #[tokio::test]
    async fn invalid_token_is_rejected_before_hashing() {
        let service = ActivationService::new(NoUsers, Tokens::default());
        let err = service.activate(req(Some("A"))).await.unwrap_err();
        assert!(is_validation(&err, INVALID_ACTIVATION_LINK), "{err:?}");
        assert_eq!(service.token_repo.activated_with(), None);
    }

    #[tokio::test]
    async fn name_required_when_admin_left_it_empty() {
        let service = ActivationService::new(NoUsers, Tokens::with_pending(None));
        for missing in [None, Some("   ")] {
            let err = service.activate(req(missing)).await.unwrap_err();
            assert!(is_validation(&err, DISPLAY_NAME_REQUIRED), "{err:?}");
        }
        // Chưa gọi kích hoạt → token chưa bị dùng, user gửi lại kèm tên được.
        assert_eq!(service.token_repo.activated_with(), None);
    }

    #[tokio::test]
    async fn keeps_admin_name_when_request_omits_it() {
        let service = ActivationService::new(NoUsers, Tokens::with_pending(Some("Tên admin đặt")));
        service.activate(req(None)).await.unwrap();
        assert_eq!(
            service.token_repo.activated_with().as_deref(),
            Some("Tên admin đặt")
        );
    }

    #[tokio::test]
    async fn request_name_overrides_admin_name() {
        let service = ActivationService::new(NoUsers, Tokens::with_pending(Some("Tên admin đặt")));
        service
            .activate(req(Some("  Tên tôi chọn ")))
            .await
            .unwrap();
        assert_eq!(
            service.token_repo.activated_with().as_deref(),
            Some("Tên tôi chọn")
        );
    }

    #[tokio::test]
    async fn inspect_returns_prefill_or_invalid_link() {
        let service = ActivationService::new(NoUsers, Tokens::with_pending(Some("Tên admin đặt")));
        let info = service
            .inspect(ActivationInfoRequest {
                token: "tok".into(),
            })
            .await
            .unwrap();
        assert_eq!(info.email, "new@erp.vn");
        assert_eq!(info.username.as_deref(), Some("Tên admin đặt"));

        let service = ActivationService::new(NoUsers, Tokens::default());
        let err = service
            .inspect(ActivationInfoRequest {
                token: "tok".into(),
            })
            .await
            .unwrap_err();
        assert!(is_validation(&err, INVALID_ACTIVATION_LINK), "{err:?}");
    }

    #[tokio::test]
    async fn missing_user_issues_nothing() {
        let service = ActivationService::new(NoUsers, Tokens::default());
        let issued = service
            .issue_token(Uuid::now_v7(), Duration::hours(72))
            .await
            .unwrap();
        assert!(issued.is_none());
    }
}
