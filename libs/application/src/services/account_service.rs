//! Tài khoản của tôi: user tự đổi tên hiển thị, đổi mật khẩu.
//!
//! Không phụ thuộc cache phiên: `change_password` trả id các phiên vừa thu hồi, API gọi
//! `AuthService::evict_sessions` (chặn ngay token của thiết bị khác) và `refresh_cached_user`.

use chrono::Utc;
use domain::{
    cache::RateLimiter,
    entities::user::UserStatus,
    repositories::{AccountRepo, UserRepo},
};
use uuid::Uuid;

use crate::{
    dto::{
        account::{ChangePasswordRequest, UpdateMeRequest},
        user::{RoleRefResponse, UserResponse, normalize_display_name},
    },
    errors::AppError,
    jobs::PasswordChangedEmailJob,
    security::{
        login_throttle::LoginThrottle,
        password::{hash_password, verify_password},
    },
    services::activation_service::DISPLAY_NAME_REQUIRED,
};

pub const NOTHING_TO_UPDATE: &str = "Không có thông tin nào để cập nhật";
pub const ACCOUNT_INACTIVE: &str = "Tài khoản không còn hoạt động";
pub const WRONG_CURRENT_PASSWORD: &str = "Mật khẩu hiện tại không đúng";
pub const SAME_PASSWORD: &str = "Mật khẩu mới phải khác mật khẩu hiện tại";
pub const PASSWORD_JUST_CHANGED: &str =
    "Mật khẩu vừa được thay đổi ở nơi khác, vui lòng thử lại";

/// Đổi mật khẩu thành công: các phiên (thiết bị khác) vừa bị thu hồi trong DB.
#[derive(Debug)]
pub struct PasswordChanged {
    pub revoked_session_ids: Vec<Uuid>,
}

pub struct AccountService<UR, RL>
where
    UR: UserRepo + AccountRepo,
    RL: RateLimiter,
{
    user_repo: UR,
    /// Dùng chung bộ đếm với đăng nhập: nhập sai mật khẩu hiện tại = một lần đăng nhập sai
    /// → kẻ giữ access token bị lộ không có thêm lượt đoán mật khẩu.
    throttle: LoginThrottle<RL>,
}

impl<UR, RL> AccountService<UR, RL>
where
    UR: UserRepo + AccountRepo,
    RL: RateLimiter,
{
    pub fn new(user_repo: UR, rate_limiter: RL) -> Self {
        Self {
            user_repo,
            throttle: LoginThrottle::new(rate_limiter),
        }
    }

    /// Role ACTIVE của user (cho `GET|PATCH /users/me`), theo tên.
    pub async fn roles(&self, user_id: Uuid) -> Result<Vec<RoleRefResponse>, AppError> {
        Ok(self
            .user_repo
            .active_roles(user_id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// `PATCH /users/me`
    pub async fn update_me(
        &self,
        user_id: Uuid,
        req: UpdateMeRequest,
    ) -> Result<UserResponse, AppError> {
        let Some(name) = req.username else {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        };
        let name = normalize_display_name(Some(name))
            .ok_or_else(|| AppError::Validation(DISPLAY_NAME_REQUIRED.into()))?;
        let user = self
            .user_repo
            .update_username(user_id, &name)
            .await?
            .ok_or_else(|| AppError::Unauthorized(ACCOUNT_INACTIVE.into()))?;
        tracing::info!(%user_id, "user tự đổi tên hiển thị");
        Ok(user.into())
    }

    /// `PUT /users/me/password`: giữ phiên `session_id` (thiết bị đang dùng), đăng xuất mọi
    /// thiết bị khác, huỷ link đặt lại mật khẩu còn hạn, xếp email báo đã đổi mật khẩu.
    pub async fn change_password(
        &self,
        user_id: Uuid,
        session_id: Uuid,
        client_ip: &str,
        req: ChangePasswordRequest,
    ) -> Result<PasswordChanged, AppError> {
        if req.new_password == req.current_password {
            return Err(AppError::Validation(SAME_PASSWORD.into()));
        }

        // Đọc từ DB, không dùng bản user trong cache phiên (có thể giữ hash cũ).
        let user = self
            .user_repo
            .find_by_id(user_id)
            .await?
            .filter(|u| u.status == UserStatus::Active)
            .ok_or_else(|| AppError::Unauthorized(ACCOUNT_INACTIVE.into()))?;
        let current_hash = user
            .password_hash
            .clone()
            .ok_or_else(|| AppError::Unauthorized(ACCOUNT_INACTIVE.into()))?;

        self.throttle
            .check(&user.email, client_ip)
            .await
            .map_err(as_password_throttle)?;

        let ok = {
            let (plain, hash) = (req.current_password, current_hash.clone());
            tokio::task::spawn_blocking(move || verify_password(&plain, &hash))
                .await
                .map_err(|e| AppError::Internal(format!("tác vụ kiểm tra mật khẩu lỗi: {e}")))?
        };
        if !ok {
            self.throttle.record_failure(&user.email, client_ip).await;
            tracing::info!(%user_id, "đổi mật khẩu: sai mật khẩu hiện tại");
            return Err(AppError::Validation(WRONG_CURRENT_PASSWORD.into()));
        }

        let new_hash = {
            let plain = req.new_password;
            tokio::task::spawn_blocking(move || hash_password(&plain))
                .await
                .map_err(|e| AppError::Internal(format!("tác vụ hash mật khẩu lỗi: {e}")))??
        };
        let outbox = PasswordChangedEmailJob {
            user_id,
            changed_at: Utc::now(),
        }
        .to_outbox()?;

        let revoked_session_ids = self
            .user_repo
            .change_password(user_id, &current_hash, &new_hash, session_id, outbox)
            .await?
            .ok_or_else(|| AppError::Conflict(PASSWORD_JUST_CHANGED.into()))?;
        self.throttle.record_success(&user.email, client_ip).await;

        tracing::info!(
            %user_id,
            revoked_sessions = revoked_session_ids.len(),
            "user tự đổi mật khẩu"
        );
        Ok(PasswordChanged {
            revoked_session_ids,
        })
    }
}

/// Thông báo của throttle viết cho màn đăng nhập → đổi lời cho màn đổi mật khẩu.
fn as_password_throttle(err: AppError) -> AppError {
    match err {
        AppError::TooManyRequests {
            retry_after_secs, ..
        } => AppError::TooManyRequests {
            message: format!(
                "Bạn đã nhập sai mật khẩu quá nhiều lần, vui lòng thử lại sau {} phút",
                retry_after_secs.div_ceil(60)
            ),
            retry_after_secs,
        },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::user::{NewPendingUser, User},
        outbox::OutboxMessage,
        repositories::{EmailThrottle, RepoError, RoleRef, UserEmailEnqueue},
    };

    use super::*;
    use crate::{jobs::topics, test_support::MemoryRateLimiter};

    struct ChangeCall {
        user_id: Uuid,
        expected_hash: String,
        new_hash: String,
        keep_session: Uuid,
        outbox: OutboxMessage,
    }

    struct FakeUsers {
        user: Mutex<Option<User>>,
        /// `change_password` trả `None` (mật khẩu vừa đổi ở nơi khác).
        stale: bool,
        revoked: Vec<Uuid>,
        changes: Mutex<Vec<ChangeCall>>,
    }

    impl UserRepo for FakeUsers {
        async fn find_by_email(&self, _: &str) -> Result<Option<User>, RepoError> {
            unimplemented!()
        }
        async fn find_by_id(&self, id: Uuid) -> Result<Option<User>, RepoError> {
            Ok(self.user.lock().unwrap().clone().filter(|u| u.id == id))
        }
        async fn create_pending(
            &self,
            _: NewPendingUser,
            _: &str,
            _: OutboxMessage,
        ) -> Result<User, RepoError> {
            unimplemented!()
        }
        async fn enqueue_user_email(
            &self,
            _: Uuid,
            _: UserStatus,
            _: &str,
            _: OutboxMessage,
            _: EmailThrottle,
        ) -> Result<UserEmailEnqueue, RepoError> {
            unimplemented!()
        }
    }

    impl AccountRepo for FakeUsers {
        async fn update_username(&self, id: Uuid, name: &str) -> Result<Option<User>, RepoError> {
            let mut user = self.user.lock().unwrap();
            Ok(user
                .as_mut()
                .filter(|u| u.id == id && u.status == UserStatus::Active)
                .map(|u| {
                    u.username = Some(name.to_owned());
                    u.clone()
                }))
        }
        async fn change_password(
            &self,
            user_id: Uuid,
            expected_hash: &str,
            new_hash: &str,
            keep_session: Uuid,
            outbox: OutboxMessage,
        ) -> Result<Option<Vec<Uuid>>, RepoError> {
            self.changes.lock().unwrap().push(ChangeCall {
                user_id,
                expected_hash: expected_hash.to_owned(),
                new_hash: new_hash.to_owned(),
                keep_session,
                outbox,
            });
            Ok((!self.stale).then(|| self.revoked.clone()))
        }
        async fn active_roles(&self, _: Uuid) -> Result<Vec<RoleRef>, RepoError> {
            Ok(vec![RoleRef {
                id: Uuid::nil(),
                name: "Kế toán".into(),
                code: None,
            }])
        }
    }

    const CURRENT: &str = "MatKhauCu@1";

    fn active_user() -> User {
        let now = Utc::now();
        User {
            id: Uuid::now_v7(),
            email: "an@erp.vn".into(),
            password_hash: Some(hash_password(CURRENT).unwrap()),
            username: Some("An".into()),
            status: UserStatus::Active,
            deactivated_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn service(user: User, stale: bool) -> AccountService<FakeUsers, MemoryRateLimiter> {
        AccountService::new(
            FakeUsers {
                user: Mutex::new(Some(user)),
                stale,
                revoked: vec![Uuid::now_v7(), Uuid::now_v7()],
                changes: Mutex::new(vec![]),
            },
            MemoryRateLimiter::default(),
        )
    }

    fn change(current: &str, new: &str) -> ChangePasswordRequest {
        ChangePasswordRequest {
            current_password: current.into(),
            new_password: new.into(),
        }
    }

    fn is(err: &AppError, f: fn(&AppError) -> Option<&String>, msg: &str) -> bool {
        f(err).is_some_and(|m| m == msg)
    }
    fn validation(e: &AppError) -> Option<&String> {
        if let AppError::Validation(m) = e { Some(m) } else { None }
    }

    #[tokio::test]
    async fn roles_map_repo_refs_to_response() {
        let user = active_user();
        let id = user.id;
        let roles = service(user, false).roles(id).await.unwrap();
        assert_eq!(roles.len(), 1);
        assert_eq!(roles[0].name, "Kế toán");
        assert_eq!(roles[0].code, None);
    }

    #[tokio::test]
    async fn update_me_trims_and_rejects_blank_or_empty_request() {
        let user = active_user();
        let id = user.id;
        let svc = service(user, false);

        let res = svc
            .update_me(id, UpdateMeRequest { username: Some("  Bình  ".into()) })
            .await
            .unwrap();
        assert_eq!(res.username.as_deref(), Some("Bình"));

        let err = svc
            .update_me(id, UpdateMeRequest { username: Some("   ".into()) })
            .await
            .unwrap_err();
        assert!(is(&err, validation, DISPLAY_NAME_REQUIRED), "{err:?}");
        let err = svc.update_me(id, UpdateMeRequest { username: None }).await.unwrap_err();
        assert!(is(&err, validation, NOTHING_TO_UPDATE), "{err:?}");
    }

    #[tokio::test]
    async fn change_password_keeps_current_session_and_queues_email() {
        let user = active_user();
        let (id, old_hash) = (user.id, user.password_hash.clone().unwrap());
        let svc = service(user, false);
        let session = Uuid::now_v7();

        let done = svc
            .change_password(id, session, "1.1.1.1", change(CURRENT, "MatKhauMoi@2"))
            .await
            .unwrap();
        assert_eq!(done.revoked_session_ids.len(), 2);

        let calls = svc.user_repo.changes.lock().unwrap();
        let call = &calls[0];
        assert_eq!((call.user_id, call.keep_session), (id, session));
        assert_eq!(call.expected_hash, old_hash);
        assert!(verify_password("MatKhauMoi@2", &call.new_hash));
        assert_eq!(call.outbox.topic, topics::EMAIL_PASSWORD_CHANGED);
        let job: PasswordChangedEmailJob = serde_json::from_str(&call.outbox.payload).unwrap();
        assert_eq!(job.user_id, id);
    }

    #[tokio::test]
    async fn wrong_current_password_counts_as_failed_login_then_blocks() {
        let user = active_user();
        let id = user.id;
        let svc = service(user, false);

        for _ in 0..5 {
            let err = svc
                .change_password(id, Uuid::now_v7(), "1.1.1.1", change("Sai@1234", "MatKhauMoi@2"))
                .await
                .unwrap_err();
            assert!(is(&err, validation, WRONG_CURRENT_PASSWORD), "{err:?}");
        }
        // Lần 6: bị chặn ngay, kể cả khi nhập đúng; cùng bộ đếm với đăng nhập.
        let err = svc
            .change_password(id, Uuid::now_v7(), "1.1.1.1", change(CURRENT, "MatKhauMoi@2"))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::TooManyRequests { message, retry_after_secs }
                if message.contains("nhập sai mật khẩu") && *retry_after_secs > 0),
            "{err:?}"
        );
        assert!(svc.throttle.check("AN@erp.vn", "1.1.1.1").await.is_err());
        assert!(svc.user_repo.changes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn rejects_same_password_stale_hash_and_inactive_user() {
        let user = active_user();
        let id = user.id;
        let err = service(user.clone(), false)
            .change_password(id, Uuid::now_v7(), "1.1.1.1", change(CURRENT, CURRENT))
            .await
            .unwrap_err();
        assert!(is(&err, validation, SAME_PASSWORD), "{err:?}");

        let err = service(user.clone(), true)
            .change_password(id, Uuid::now_v7(), "1.1.1.1", change(CURRENT, "MatKhauMoi@2"))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == PASSWORD_JUST_CHANGED), "{err:?}");

        let deactivated = User {
            status: UserStatus::Deactivated,
            ..user
        };
        let err = service(deactivated, false)
            .change_password(id, Uuid::now_v7(), "1.1.1.1", change(CURRENT, "MatKhauMoi@2"))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Unauthorized(_)), "{err:?}");
    }
}
