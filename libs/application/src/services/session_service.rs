//! Phiên đăng nhập (thiết bị): user tự quản lý phiên của mình; admin có `USER_SESSION_REVOKE`
//! xem và thu hồi phiên của người khác.
//!
//! Không phụ thuộc cache phiên: các hàm thu hồi trả id phiên vừa thu hồi trong DB, API gọi
//! `AuthService::evict_sessions` để chặn ngay access token đang dùng.

use domain::{
    permissions::UserSessionRevoke,
    repositories::{RoleRepo, SessionRepo, UserRepo, revoke_reason},
};
use uuid::Uuid;

use crate::{
    authz::{Actor, Granted},
    dto::session::SessionResponse,
    errors::AppError,
    services::guards::{ensure_can_manage, ensure_not_self},
};

pub const SESSION_NOT_FOUND: &str = "Không tìm thấy phiên đăng nhập";
pub const USE_LOGOUT_FOR_CURRENT: &str =
    "Đây là phiên bạn đang dùng; hãy dùng chức năng đăng xuất";
pub const USE_OWN_SESSIONS: &str =
    "Hãy quản lý phiên đăng nhập của chính bạn ở mục tài khoản của tôi";
pub const USER_NOT_FOUND: &str = "Không tìm thấy người dùng";

pub struct SessionService<SR, UR, RR>
where
    SR: SessionRepo,
    UR: UserRepo,
    RR: RoleRepo,
{
    session_repo: SR,
    user_repo: UR,
    role_repo: RR,
}

impl<SR, UR, RR> SessionService<SR, UR, RR>
where
    SR: SessionRepo,
    UR: UserRepo,
    RR: RoleRepo,
{
    pub fn new(session_repo: SR, user_repo: UR, role_repo: RR) -> Self {
        Self {
            session_repo,
            user_repo,
            role_repo,
        }
    }

    // ------------------------------------------------------------ của tôi

    /// `GET /users/me/sessions`: thiết bị đang dùng được đánh dấu `current`.
    pub async fn list_mine(
        &self,
        user_id: Uuid,
        current: Uuid,
    ) -> Result<Vec<SessionResponse>, AppError> {
        let sessions = self.session_repo.list_active_for_user(user_id).await?;
        Ok(sessions
            .into_iter()
            .map(|s| SessionResponse::new(s, Some(current)))
            .collect())
    }

    /// `DELETE /users/me/sessions/{session_id}`: đăng xuất một thiết bị khác.
    pub async fn revoke_mine(
        &self,
        user_id: Uuid,
        current: Uuid,
        session_id: Uuid,
    ) -> Result<(), AppError> {
        if session_id == current {
            return Err(AppError::Validation(USE_LOGOUT_FOR_CURRENT.into()));
        }
        // Phiên của người khác cũng trả 404: không lộ id phiên tồn tại.
        if !self
            .session_repo
            .revoke_for_user(user_id, session_id, revoke_reason::USER)
            .await?
        {
            return Err(AppError::NotFound(SESSION_NOT_FOUND.into()));
        }
        tracing::info!(%user_id, %session_id, "user tự thu hồi phiên");
        Ok(())
    }

    /// `POST /users/me/sessions/revoke-others`: đăng xuất mọi thiết bị khác.
    pub async fn revoke_my_others(
        &self,
        user_id: Uuid,
        current: Uuid,
    ) -> Result<Vec<Uuid>, AppError> {
        let revoked = self
            .session_repo
            .revoke_all_for_user(user_id, Some(current), revoke_reason::USER)
            .await?;
        tracing::info!(%user_id, revoked = revoked.len(), "user đăng xuất mọi thiết bị khác");
        Ok(revoked)
    }

    // ------------------------------------------------------------ admin

    /// `GET /users/{id}/sessions`
    pub async fn list_for_user(
        &self,
        _granted: Granted<UserSessionRevoke>,
        actor: &Actor,
        user_id: Uuid,
    ) -> Result<Vec<SessionResponse>, AppError> {
        self.ensure_manageable(actor, user_id).await?;
        let sessions = self.session_repo.list_active_for_user(user_id).await?;
        Ok(sessions
            .into_iter()
            .map(|s| SessionResponse::new(s, None))
            .collect())
    }

    /// `DELETE /users/{id}/sessions/{session_id}`
    pub async fn revoke_for_user(
        &self,
        _granted: Granted<UserSessionRevoke>,
        actor: &Actor,
        user_id: Uuid,
        session_id: Uuid,
    ) -> Result<(), AppError> {
        self.ensure_manageable(actor, user_id).await?;
        if !self
            .session_repo
            .revoke_for_user(user_id, session_id, revoke_reason::FORCED)
            .await?
        {
            return Err(AppError::NotFound(SESSION_NOT_FOUND.into()));
        }
        tracing::info!(actor = %actor.audit_id(), %user_id, %session_id, "admin thu hồi phiên");
        Ok(())
    }

    /// `DELETE /users/{id}/sessions`: đăng xuất user khỏi mọi thiết bị.
    pub async fn revoke_all_for_user(
        &self,
        _granted: Granted<UserSessionRevoke>,
        actor: &Actor,
        user_id: Uuid,
    ) -> Result<Vec<Uuid>, AppError> {
        self.ensure_manageable(actor, user_id).await?;
        let revoked = self
            .session_repo
            .revoke_all_for_user(user_id, None, revoke_reason::FORCED)
            .await?;
        tracing::info!(
            actor = %actor.audit_id(),
            %user_id,
            revoked = revoked.len(),
            "admin thu hồi mọi phiên"
        );
        Ok(revoked)
    }

    /// Không tự thao tác qua endpoint admin → user phải tồn tại → quyền target ⊆ actor.
    async fn ensure_manageable(&self, actor: &Actor, user_id: Uuid) -> Result<(), AppError> {
        ensure_not_self(actor, user_id, USE_OWN_SESSIONS)?;
        if self.user_repo.find_by_id(user_id).await?.is_none() {
            return Err(AppError::NotFound(USER_NOT_FOUND.into()));
        }
        ensure_can_manage(&self.role_repo, actor, user_id).await
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Mutex};

    use chrono::{DateTime, Duration, Utc};
    use domain::{
        entities::{
            session::{DeviceType, NewSession, Session},
            user::{NewPendingUser, User, UserStatus},
        },
        outbox::OutboxMessage,
        permissions::codes,
        repositories::{AssignableRole, EmailThrottle, RepoError, RoleOption, UserEmailEnqueue},
    };

    use super::*;

    fn session(user_id: Uuid) -> Session {
        let now = Utc::now();
        Session {
            id: Uuid::now_v7(),
            user_id,
            refresh_token_hash: "h".repeat(64),
            previous_token_hash: None,
            rotated_at: None,
            device_name: Some("iPhone".into()),
            device_type: DeviceType::Mobile,
            app_version: Some("1.0".into()),
            user_agent: None,
            ip_address: Some("1.1.1.1".into()),
            revoked_at: None,
            revoke_reason: None,
            last_seen_at: now,
            expires_at: now + Duration::days(7),
            absolute_expires_at: now + Duration::days(1),
            created_at: now,
            updated_at: now,
        }
    }

    /// Phiên còn sống theo user; ghi lại (session_id, reason) mỗi lần thu hồi.
    #[derive(Default)]
    struct FakeSessions {
        alive: Mutex<Vec<Session>>,
        revoked: Mutex<Vec<(Uuid, String)>>,
    }

    impl SessionRepo for FakeSessions {
        async fn create(&self, _: NewSession) -> Result<Session, RepoError> {
            unimplemented!()
        }
        async fn find_by_id(&self, _: Uuid) -> Result<Option<Session>, RepoError> {
            unimplemented!()
        }
        async fn touch_last_seen(&self, _: Uuid, _: DateTime<Utc>) -> Result<bool, RepoError> {
            unimplemented!()
        }
        async fn revoke(&self, _: Uuid, _: &str) -> Result<(), RepoError> {
            unimplemented!()
        }
        async fn rotate(
            &self,
            _: Uuid,
            _: &str,
            _: &str,
            _: DateTime<Utc>,
        ) -> Result<Option<Session>, RepoError> {
            unimplemented!()
        }
        async fn active_ids_for_user(&self, _: Uuid) -> Result<Vec<Uuid>, RepoError> {
            unimplemented!()
        }
        async fn list_active_for_user(&self, user_id: Uuid) -> Result<Vec<Session>, RepoError> {
            let alive = self.alive.lock().unwrap();
            Ok(alive.iter().filter(|s| s.user_id == user_id).cloned().collect())
        }
        async fn revoke_for_user(
            &self,
            user_id: Uuid,
            session_id: Uuid,
            reason: &str,
        ) -> Result<bool, RepoError> {
            let mut alive = self.alive.lock().unwrap();
            let before = alive.len();
            alive.retain(|s| !(s.id == session_id && s.user_id == user_id));
            let hit = alive.len() < before;
            if hit {
                self.revoked.lock().unwrap().push((session_id, reason.into()));
            }
            Ok(hit)
        }
        async fn revoke_all_for_user(
            &self,
            user_id: Uuid,
            except: Option<Uuid>,
            reason: &str,
        ) -> Result<Vec<Uuid>, RepoError> {
            let mut alive = self.alive.lock().unwrap();
            let (gone, keep): (Vec<_>, Vec<_>) = alive
                .drain(..)
                .partition(|s| s.user_id == user_id && Some(s.id) != except);
            *alive = keep;
            let ids: Vec<Uuid> = gone.iter().map(|s| s.id).collect();
            self.revoked
                .lock()
                .unwrap()
                .extend(ids.iter().map(|id| (*id, reason.to_owned())));
            Ok(ids)
        }
    }

    /// `users`: id → vai trò user đó giữ (user tồn tại khi có trong map); `grants`: id → vai trò
    /// user đó gán được; `super_admins`: user có vai trò Super Admin.
    #[derive(Default)]
    struct FakeDirectory {
        users: HashMap<Uuid, Vec<Uuid>>,
        grants: HashMap<Uuid, Vec<Uuid>>,
        super_admins: Vec<Uuid>,
    }

    impl UserRepo for FakeDirectory {
        async fn find_by_email(&self, _: &str) -> Result<Option<User>, RepoError> {
            unimplemented!()
        }
        async fn find_by_id(&self, id: Uuid) -> Result<Option<User>, RepoError> {
            let now = Utc::now();
            Ok(self.users.contains_key(&id).then(|| User {
                id,
                email: format!("{id}@erp.vn"),
                password_hash: None,
                username: None,
                status: UserStatus::Active,
                deactivated_at: None,
                created_at: now,
                updated_at: now,
            }))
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

    impl RoleRepo for FakeDirectory {
        async fn find_permission_codes_for_user(&self, _: Uuid) -> Result<Vec<String>, RepoError> {
            Ok(vec![])
        }
        async fn is_super_admin(&self, id: Uuid) -> Result<bool, RepoError> {
            Ok(self.super_admins.contains(&id))
        }
        async fn find_grantable_role_ids(&self, id: Uuid) -> Result<Vec<Uuid>, RepoError> {
            Ok(self.grants.get(&id).cloned().unwrap_or_default())
        }
        async fn find_role_ids_for_user(&self, id: Uuid) -> Result<Vec<Uuid>, RepoError> {
            Ok(self.users.get(&id).cloned().unwrap_or_default())
        }
        async fn list_active_roles(
            &self,
            _: Option<&[Uuid]>,
        ) -> Result<Vec<RoleOption>, RepoError> {
            unimplemented!()
        }
        async fn find_assignable(&self, _: &[Uuid]) -> Result<Vec<AssignableRole>, RepoError> {
            unimplemented!()
        }
    }

    struct Fixture {
        svc: SessionService<FakeSessions, FakeDirectory, FakeDirectory>,
        me: Uuid,
        current: Uuid,
        other_device: Uuid,
        /// Giữ vai trò admin gán được, có 2 phiên.
        staff: Uuid,
        /// Giữ cùng vai trò với admin (không nằm trong phạm vi gán của admin).
        boss: Uuid,
        /// Super Admin → chỉ Super Admin đụng được.
        owner: Uuid,
    }

    fn fixture() -> Fixture {
        let (me, staff, boss, owner) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        let role_ids = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
        let mine = [session(me), session(me)];
        let staff_sessions = [session(staff), session(staff)];
        let (current, other_device) = (mine[0].id, mine[1].id);
        let sessions = FakeSessions::default();
        sessions
            .alive
            .lock()
            .unwrap()
            .extend(mine.into_iter().chain(staff_sessions).chain([session(boss)]));
        let directory = || {
            let (hr_role, worker_role, super_role) = (role_ids[0], role_ids[1], role_ids[2]);
            let users = HashMap::from([
                (me, vec![hr_role]),
                (staff, vec![worker_role]),
                (boss, vec![hr_role]),
                (owner, vec![super_role]),
            ]);
            FakeDirectory {
                users,
                grants: HashMap::from([(me, vec![worker_role])]),
                super_admins: vec![owner],
            }
        };
        Fixture {
            svc: SessionService::new(sessions, directory(), directory()),
            me,
            current,
            other_device,
            staff,
            boss,
            owner,
        }
    }

    fn admin(f: &Fixture) -> Actor {
        Actor::user(f.me, [codes::USER_SESSION_REVOKE, codes::USER_VIEW].map(String::from))
    }

    fn revoked(f: &Fixture) -> Vec<(Uuid, String)> {
        f.svc.session_repo.revoked.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn my_sessions_mark_current_and_cap_expiry_at_absolute() {
        let f = fixture();
        let list = f.svc.list_mine(f.me, f.current).await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list.iter().filter(|s| s.current).map(|s| s.id).collect::<Vec<_>>(), [f.current]);
        // Hạn trượt 7 ngày nhưng hạn tuyệt đối 1 ngày → hiện 1 ngày.
        assert!(list[0].expires_at < Utc::now() + Duration::days(2));
    }

    #[tokio::test]
    async fn revoke_mine_rejects_current_and_foreign_sessions() {
        let f = fixture();
        let err = f.svc.revoke_mine(f.me, f.current, f.current).await.unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == USE_LOGOUT_FOR_CURRENT), "{err:?}");

        let staff_session = f.svc.session_repo.list_active_for_user(f.staff).await.unwrap()[0].id;
        let err = f.svc.revoke_mine(f.me, f.current, staff_session).await.unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == SESSION_NOT_FOUND), "{err:?}");
        assert!(revoked(&f).is_empty());

        f.svc.revoke_mine(f.me, f.current, f.other_device).await.unwrap();
        assert_eq!(revoked(&f), [(f.other_device, "USER".to_owned())]);
    }

    #[tokio::test]
    async fn revoke_my_others_keeps_current_device() {
        let f = fixture();
        assert_eq!(f.svc.revoke_my_others(f.me, f.current).await.unwrap(), [f.other_device]);
        let left = f.svc.list_mine(f.me, f.current).await.unwrap();
        assert_eq!(left.iter().map(|s| s.id).collect::<Vec<_>>(), [f.current]);
    }

    #[tokio::test]
    async fn admin_manages_lower_users_only_and_not_self() {
        let f = fixture();
        let actor = admin(&f);
        let granted = || actor.require::<UserSessionRevoke>().unwrap();

        let list = f.svc.list_for_user(granted(), &actor, f.staff).await.unwrap();
        assert!(list.len() == 2 && list.iter().all(|s| !s.current));
        let ids = f.svc.revoke_all_for_user(granted(), &actor, f.staff).await.unwrap();
        assert_eq!(ids.len(), 2);
        assert!(revoked(&f).iter().all(|(_, reason)| reason == "FORCED"));

        let err = f
            .svc
            .list_for_user(granted(), &actor, f.boss)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(_)), "{err:?}");
        let err = f
            .svc
            .revoke_all_for_user(granted(), &actor, f.owner)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(_)), "{err:?}");
        let err = f
            .svc
            .revoke_all_for_user(granted(), &actor, f.me)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Forbidden(m) if m == USE_OWN_SESSIONS),
            "{err:?}"
        );
        let err = f
            .svc
            .list_for_user(granted(), &actor, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::NotFound(m) if m == USER_NOT_FOUND),
            "{err:?}"
        );
        let err = f
            .svc
            .revoke_for_user(granted(), &actor, f.staff, f.other_device)
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == SESSION_NOT_FOUND), "{err:?}");
    }
}
