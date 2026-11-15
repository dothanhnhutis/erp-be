use domain::{
    cache::PermissionCache,
    entities::user::{NewPendingUser, UserStatus},
    permissions::{UserCreate, UserDeactivate, UserDelete, UserUpdate, UserView},
    repositories::{
        EmailThrottle, RoleRepo, UserAdminRepo, UserChange, UserEmailEnqueue, UserPatch, UserRepo,
    },
};
use uuid::Uuid;

use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        user::{
            CreateUserRequest, UpdateUserRequest, UpdateUserStatusRequest, UserDetailResponse,
            UserListQuery, UserResponse, normalize_display_name,
        },
    },
    errors::{AppError, ROLE_NOT_ASSIGNABLE},
    jobs::ActivationEmailJob,
    services::activation_service::DISPLAY_NAME_REQUIRED,
};

pub const ROLE_ESCALATION: &str = "Không thể gán vai trò có quyền vượt quá quyền của bạn";
pub const USER_NOT_FOUND: &str = "Không tìm thấy người dùng";
pub const TARGET_TOO_POWERFUL: &str =
    "Không thể thao tác trên người dùng có quyền vượt quá quyền của bạn";
pub const SELF_CHANGE_ROLES: &str = "Không thể tự đổi vai trò của chính mình";
pub const SELF_CHANGE_STATUS: &str = "Không thể tự đổi trạng thái tài khoản của chính mình";
pub const SELF_DELETE: &str = "Không thể tự xoá tài khoản của chính mình";
pub const LAST_SUPER_ADMIN: &str = "Phải còn ít nhất một Super Admin đang hoạt động";
pub const NOTHING_TO_UPDATE: &str = "Không có thay đổi nào";
pub const PENDING_CANNOT_CHANGE_STATUS: &str =
    "Tài khoản chưa kích hoạt nên không đổi trạng thái được; hãy xoá nếu không dùng";
pub const ALREADY_IN_STATUS: &str = "Tài khoản đã ở trạng thái này";

/// Admin gửi lại email kích hoạt: chỉ chống double-click (60 giây giữa 2 lần, tính cả lúc
/// tạo user), KHÔNG giới hạn số lần trong ngày.
pub const ADMIN_EMAIL_THROTTLE: EmailThrottle = EmailThrottle {
    min_interval_secs: 60,
    max_per_day: None,
};

/// Kết quả đổi trạng thái: user sau khi đổi + phiên vừa bị thu hồi (tầng gọi xoá cache phiên).
#[derive(Debug)]
pub struct UserStatusChanged {
    pub user: UserDetailResponse,
    pub revoked_sessions: Vec<Uuid>,
}

/// Quản trị người dùng.
///
/// Luật chung cho sửa / đổi trạng thái / xoá (ngoài quyền thô `Granted<P>` ở tầng gọi):
/// - không tự đổi vai trò, tự đổi trạng thái, tự xoá chính mình → 403;
/// - chỉ thao tác trên user có toàn bộ quyền ⊆ quyền của actor → 403;
/// - vai trò gán mới phải còn gán được (422) và có quyền ⊆ quyền của actor (403);
/// - repo bảo đảm luôn còn ít nhất 1 Super Admin đang hoạt động → 409.
pub struct UserService<UR, RR, PC>
where
    UR: UserRepo + UserAdminRepo,
    RR: RoleRepo,
    PC: PermissionCache,
{
    user_repo: UR,
    role_repo: RR,
    perm_cache: PC,
}

impl<UR, RR, PC> UserService<UR, RR, PC>
where
    UR: UserRepo + UserAdminRepo,
    RR: RoleRepo,
    PC: PermissionCache,
{
    pub fn new(user_repo: UR, role_repo: RR, perm_cache: PC) -> Self {
        Self {
            user_repo,
            role_repo,
            perm_cache,
        }
    }

    /// Tạo user PENDING_PASSWORD + gán role, và xếp job gửi email kích hoạt (outbox, cùng transaction).
    ///
    /// `Granted<UserCreate>`: tầng gọi đã kiểm tra quyền thô. Ở đây kiểm luật theo dữ liệu:
    /// - role phải tồn tại và còn gán được → 422
    /// - chống leo thang quyền: mọi permission của role được gán phải nằm trong quyền của actor → 403
    pub async fn create_user(
        &self,
        _granted: Granted<UserCreate>,
        actor: &Actor,
        input: CreateUserRequest,
    ) -> Result<UserResponse, AppError> {
        let email = input.email.trim().to_lowercase();
        let username = normalize_display_name(input.username);
        let role_ids = dedup(input.role_ids);
        self.ensure_assignable(actor, &role_ids).await?;

        let id = Uuid::now_v7();
        let outbox = ActivationEmailJob { user_id: id }.to_outbox()?;
        let user = self
            .user_repo
            .create_pending(
                NewPendingUser {
                    id,
                    email,
                    username,
                    role_ids,
                },
                &actor.audit_id(),
                outbox,
            )
            .await?;

        Ok(user.into())
    }

    /// Xếp lịch gửi lại email kích hoạt (outbox → erp-worker sinh token mới và gửi).
    ///
    /// Không cần chống leo thang quyền: token đi tới hộp mail của chính user đó, người gửi
    /// lại không nhận được token. Link cũ vẫn dùng được tới khi hết hạn; kích hoạt bằng link
    /// nào cũng vô hiệu mọi link còn lại.
    pub async fn resend_activation_email(
        &self,
        _granted: Granted<UserCreate>,
        actor: &Actor,
        user_id: Uuid,
    ) -> Result<(), AppError> {
        let outbox = ActivationEmailJob { user_id }.to_outbox()?;
        match self
            .user_repo
            .enqueue_user_email(
                user_id,
                UserStatus::PendingPassword,
                &actor.audit_id(),
                outbox,
                ADMIN_EMAIL_THROTTLE,
            )
            .await?
        {
            UserEmailEnqueue::Enqueued => {
                // outbox_events không được audit → ghi log ai đã yêu cầu gửi lại.
                tracing::info!(actor = %actor.audit_id(), %user_id, "xếp lịch gửi lại email kích hoạt");
                Ok(())
            }
            UserEmailEnqueue::NotFound => Err(AppError::NotFound(USER_NOT_FOUND.into())),
            UserEmailEnqueue::WrongStatus => Err(AppError::Conflict(
                "Tài khoản đã được kích hoạt hoặc không còn chờ kích hoạt".into(),
            )),
            UserEmailEnqueue::TooSoon { retry_after_secs } => Err(AppError::TooManyRequests {
                message: format!(
                    "Vừa gửi email kích hoạt, vui lòng thử lại sau {retry_after_secs} giây"
                ),
                retry_after_secs,
            }),
        }
    }

    /// Danh sách user chưa xoá, phân trang + lọc + sắp xếp.
    pub async fn list(
        &self,
        _granted: Granted<UserView>,
        query: UserListQuery,
    ) -> Result<Page<UserDetailResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.user_repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<UserView>,
        id: Uuid,
    ) -> Result<UserDetailResponse, AppError> {
        self.user_repo
            .find_with_roles(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(USER_NOT_FOUND.into()))
    }

    /// Sửa tên hiển thị và/hoặc thay toàn bộ vai trò.
    pub async fn update(
        &self,
        _granted: Granted<UserUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateUserRequest,
    ) -> Result<UserDetailResponse, AppError> {
        let username = match req.username {
            None => None,
            Some(name) => Some(
                normalize_display_name(Some(name))
                    .ok_or_else(|| AppError::Validation(DISPLAY_NAME_REQUIRED.into()))?,
            ),
        };
        let role_ids = req.role_ids.map(dedup);
        if username.is_none() && role_ids.is_none() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }

        if role_ids.is_some() {
            ensure_not_self(actor, id, SELF_CHANGE_ROLES)?;
        }
        self.ensure_can_manage(actor, id).await?;
        if let Some(ids) = &role_ids {
            self.ensure_assignable(actor, ids).await?;
        }

        let roles_changed = role_ids.is_some();
        let patch = UserPatch { username, role_ids };
        let user = match self.user_repo.update(id, patch, &actor.audit_id()).await? {
            UserChange::Done(user) => user,
            other => return Err(change_error(other)),
        };

        if roles_changed {
            self.forget_permissions(id).await;
        }
        tracing::info!(actor = %actor.audit_id(), user_id = %id, roles_changed, "đã sửa người dùng");
        Ok(user.into())
    }

    /// Vô hiệu hoá (thu hồi mọi phiên + token) hoặc kích hoạt lại.
    pub async fn set_status(
        &self,
        _granted: Granted<UserDeactivate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateUserStatusRequest,
    ) -> Result<UserStatusChanged, AppError> {
        ensure_not_self(actor, id, SELF_CHANGE_STATUS)?;
        self.ensure_can_manage(actor, id).await?;

        let status: UserStatus = req.status.into();
        match self
            .user_repo
            .set_status(id, status, &actor.audit_id())
            .await?
        {
            UserChange::Done(m) => {
                tracing::info!(
                    actor = %actor.audit_id(),
                    user_id = %id,
                    status = status.as_str(),
                    revoked_sessions = m.revoked_sessions.len(),
                    "đã đổi trạng thái người dùng"
                );
                Ok(UserStatusChanged {
                    user: m.user.into(),
                    revoked_sessions: m.revoked_sessions,
                })
            }
            other => Err(change_error(other)),
        }
    }

    /// Xoá mềm (thu hồi mọi phiên + token). Trả id các phiên vừa thu hồi.
    pub async fn delete(
        &self,
        _granted: Granted<UserDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<Vec<Uuid>, AppError> {
        ensure_not_self(actor, id, SELF_DELETE)?;
        self.ensure_can_manage(actor, id).await?;

        match self.user_repo.soft_delete(id, &actor.audit_id()).await? {
            UserChange::Done(revoked) => {
                self.forget_permissions(id).await;
                tracing::info!(actor = %actor.audit_id(), user_id = %id, "đã xoá mềm người dùng");
                Ok(revoked)
            }
            other => Err(change_error(other)),
        }
    }

    /// Vai trò phải còn gán được (422) và có toàn bộ quyền ⊆ quyền của actor (403).
    async fn ensure_assignable(&self, actor: &Actor, role_ids: &[Uuid]) -> Result<(), AppError> {
        if role_ids.is_empty() {
            return Ok(());
        }
        let roles = self.role_repo.find_assignable(role_ids).await?;
        if roles.len() != role_ids.len() {
            return Err(AppError::Validation(ROLE_NOT_ASSIGNABLE.into()));
        }
        if let Some(code) = roles
            .iter()
            .flat_map(|r| r.permission_codes.iter())
            .find(|code| !actor.has(code))
        {
            tracing::info!(actor = %actor.audit_id(), permission = %code, "từ chối: gán role vượt quyền");
            return Err(AppError::Forbidden(ROLE_ESCALATION.into()));
        }
        Ok(())
    }

    /// Target có quyền mà actor không có → 403 (người quyền thấp không đụng được người quyền cao).
    async fn ensure_can_manage(&self, actor: &Actor, target: Uuid) -> Result<(), AppError> {
        let codes = self.role_repo.find_permission_codes_for_user(target).await?;
        if let Some(code) = codes.iter().find(|code| !actor.has(code)) {
            tracing::info!(
                actor = %actor.audit_id(),
                target = %target,
                permission = %code,
                "từ chối: thao tác trên user có quyền cao hơn"
            );
            return Err(AppError::Forbidden(TARGET_TOO_POWERFUL.into()));
        }
        Ok(())
    }

    async fn forget_permissions(&self, user_id: Uuid) {
        if let Err(e) = self.perm_cache.invalidate_user(user_id).await {
            tracing::warn!(%user_id, "xoá cache quyền lỗi: {e}");
        }
    }
}

fn dedup(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn ensure_not_self(actor: &Actor, target: Uuid, message: &str) -> Result<(), AppError> {
    if actor.user_id() == Some(target) {
        return Err(AppError::Forbidden(message.into()));
    }
    Ok(())
}

fn change_error<T>(change: UserChange<T>) -> AppError {
    match change {
        UserChange::NotFound => AppError::NotFound(USER_NOT_FOUND.into()),
        UserChange::LastSuperAdmin => AppError::Conflict(LAST_SUPER_ADMIN.into()),
        UserChange::WrongStatus {
            current: UserStatus::PendingPassword,
        } => AppError::Conflict(PENDING_CANNOT_CHANGE_STATUS.into()),
        UserChange::WrongStatus { .. } => AppError::Conflict(ALREADY_IN_STATUS.into()),
        UserChange::Done(_) => AppError::Internal("change_error gọi với Done".into()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use domain::{
        entities::user::User,
        outbox::OutboxMessage,
        pagination::{PageRequest, Paged},
        permissions::{Permission, codes},
        repositories::{
            AssignableRole, RepoError, RoleRef, UserFilter, UserMutation, UserWithRoles,
        },
    };

    use super::*;
    use crate::{dto::user::TargetUserStatus, jobs::topics, test_support::FakePermCache};

    /// `roles`: vai trò gán được; `target_codes`: quyền hiện có của user bị thao tác.
    #[derive(Default)]
    struct FakeRoles {
        roles: Vec<AssignableRole>,
        target_codes: Vec<String>,
    }

    fn roles(roles: Vec<AssignableRole>) -> FakeRoles {
        FakeRoles {
            roles,
            ..Default::default()
        }
    }

    impl RoleRepo for FakeRoles {
        async fn find_permission_codes_for_user(&self, _: Uuid) -> Result<Vec<String>, RepoError> {
            Ok(self.target_codes.clone())
        }

        async fn find_assignable(&self, ids: &[Uuid]) -> Result<Vec<AssignableRole>, RepoError> {
            Ok(self
                .roles
                .iter()
                .filter(|r| ids.contains(&r.id))
                .cloned()
                .collect())
        }
    }

    /// (user_id, expected, actor, outbox, throttle) của một lần gọi `enqueue_user_email`.
    type EnqueueCall = (Uuid, UserStatus, String, OutboxMessage, EmailThrottle);

    #[derive(Default)]
    struct FakeUsers {
        created: Mutex<Vec<(NewPendingUser, String, OutboxMessage)>>,
        /// Kết quả `enqueue_user_email` trả về; None = Enqueued.
        resend_outcome: Option<UserEmailEnqueue>,
        /// Các lần gọi `enqueue_user_email`.
        resent: Mutex<Vec<EnqueueCall>>,
        /// Kết quả các thao tác quản trị; None = Done với user mẫu.
        change_outcome: Option<UserChange<()>>,
        /// Tên các thao tác quản trị đã gọi (để kiểm tra bị chặn trước khi tới repo).
        admin_calls: Mutex<Vec<&'static str>>,
        patches: Mutex<Vec<UserPatch>>,
    }

    impl FakeUsers {
        fn calls(&self) -> Vec<&'static str> {
            self.admin_calls.lock().unwrap().clone()
        }

        fn outcome<T>(&self, done: T) -> UserChange<T> {
            match self.change_outcome.clone() {
                None | Some(UserChange::Done(())) => UserChange::Done(done),
                Some(UserChange::NotFound) => UserChange::NotFound,
                Some(UserChange::LastSuperAdmin) => UserChange::LastSuperAdmin,
                Some(UserChange::WrongStatus { current }) => UserChange::WrongStatus { current },
            }
        }
    }

    fn sample_user(id: Uuid) -> UserWithRoles {
        let now = Utc::now();
        UserWithRoles {
            user: User {
                id,
                email: "a@erp.vn".into(),
                password_hash: Some("hash".into()),
                username: Some("A".into()),
                status: UserStatus::Active,
                deactivated_at: None,
                created_at: now,
                updated_at: now,
            },
            roles: vec![RoleRef {
                id: Uuid::now_v7(),
                name: "Kế toán".into(),
                code: None,
            }],
        }
    }

    impl UserRepo for FakeUsers {
        async fn find_by_email(&self, _: &str) -> Result<Option<User>, RepoError> {
            Ok(None)
        }

        async fn find_by_id(&self, _: Uuid) -> Result<Option<User>, RepoError> {
            Ok(None)
        }

        async fn create_pending(
            &self,
            user: NewPendingUser,
            actor: &str,
            outbox: OutboxMessage,
        ) -> Result<User, RepoError> {
            let now = Utc::now();
            let created = User {
                id: user.id,
                email: user.email.clone(),
                password_hash: None,
                username: user.username.clone(),
                status: UserStatus::PendingPassword,
                deactivated_at: None,
                created_at: now,
                updated_at: now,
            };
            self.created
                .lock()
                .unwrap()
                .push((user, actor.to_owned(), outbox));
            Ok(created)
        }

        async fn enqueue_user_email(
            &self,
            user_id: Uuid,
            expected: UserStatus,
            actor: &str,
            outbox: OutboxMessage,
            throttle: EmailThrottle,
        ) -> Result<UserEmailEnqueue, RepoError> {
            self.resent
                .lock()
                .unwrap()
                .push((user_id, expected, actor.to_owned(), outbox, throttle));
            Ok(self.resend_outcome.unwrap_or(UserEmailEnqueue::Enqueued))
        }
    }

    impl UserAdminRepo for FakeUsers {
        async fn list(
            &self,
            _: &UserFilter,
            _: PageRequest,
        ) -> Result<Paged<UserWithRoles>, RepoError> {
            self.admin_calls.lock().unwrap().push("list");
            Ok(Paged {
                items: vec![sample_user(Uuid::now_v7())],
                total: 41,
            })
        }

        async fn find_with_roles(&self, id: Uuid) -> Result<Option<UserWithRoles>, RepoError> {
            Ok(match self.change_outcome {
                Some(UserChange::NotFound) => None,
                _ => Some(sample_user(id)),
            })
        }

        async fn update(
            &self,
            id: Uuid,
            patch: UserPatch,
            _: &str,
        ) -> Result<UserChange<UserWithRoles>, RepoError> {
            self.admin_calls.lock().unwrap().push("update");
            self.patches.lock().unwrap().push(patch);
            Ok(self.outcome(sample_user(id)))
        }

        async fn set_status(
            &self,
            id: Uuid,
            _: UserStatus,
            _: &str,
        ) -> Result<UserChange<UserMutation>, RepoError> {
            self.admin_calls.lock().unwrap().push("set_status");
            Ok(self.outcome(UserMutation {
                user: sample_user(id),
                revoked_sessions: vec![Uuid::now_v7()],
            }))
        }

        async fn soft_delete(&self, _: Uuid, _: &str) -> Result<UserChange<Vec<Uuid>>, RepoError> {
            self.admin_calls.lock().unwrap().push("soft_delete");
            Ok(self.outcome(vec![Uuid::now_v7(), Uuid::now_v7()]))
        }
    }

    type Service = UserService<FakeUsers, FakeRoles, FakePermCache>;

    fn service(users: FakeUsers, roles: FakeRoles) -> Service {
        UserService::new(users, roles, FakePermCache::default())
    }

    fn role(codes: &[&str]) -> AssignableRole {
        AssignableRole {
            id: Uuid::now_v7(),
            permission_codes: codes.iter().map(|c| c.to_string()).collect(),
        }
    }

    fn actor(codes: &[&str]) -> Actor {
        Actor::user(Uuid::now_v7(), codes.iter().map(|c| c.to_string()))
    }

    fn grant<P: Permission>(actor: &Actor) -> Granted<P> {
        actor.require::<P>().unwrap()
    }

    fn request(role_ids: Vec<Uuid>) -> CreateUserRequest {
        CreateUserRequest {
            email: "  New.User@ERP.vn ".into(),
            username: Some("  Nguyễn Văn A ".into()),
            role_ids,
        }
    }

    fn forbidden(err: &AppError, msg: &str) -> bool {
        matches!(err, AppError::Forbidden(m) if m == msg)
    }

    // ---------------------------------------------------------------- tạo user

    #[tokio::test]
    async fn creates_pending_user_and_queues_activation_email() {
        let viewer = role(&[codes::USER_VIEW]);
        let service = service(FakeUsers::default(), roles(vec![viewer.clone()]));
        let actor = actor(&[codes::USER_CREATE, codes::USER_VIEW]);

        // gửi trùng role → được loại trùng
        let res = service
            .create_user(grant(&actor), &actor, request(vec![viewer.id, viewer.id]))
            .await
            .unwrap();
        assert_eq!(res.email, "new.user@erp.vn");
        assert_eq!(res.username.as_deref(), Some("Nguyễn Văn A"));
        assert_eq!(res.status, UserStatus::PendingPassword);

        let created = service.user_repo.created.lock().unwrap();
        let (user, audit_actor, outbox) = &created[0];
        assert_eq!(user.role_ids, vec![viewer.id]);
        assert_eq!(audit_actor, &actor.audit_id());
        assert_eq!(outbox.topic, topics::EMAIL_ACTIVATION);
        let job: ActivationEmailJob = serde_json::from_str(&outbox.payload).unwrap();
        assert_eq!(job.user_id, user.id);
    }

    #[tokio::test]
    async fn rejects_role_with_more_permissions_than_actor() {
        let admin_role = role(&[codes::USER_VIEW, codes::ROLE_DELETE]);
        let service = service(FakeUsers::default(), roles(vec![admin_role.clone()]));
        let actor = actor(&[codes::USER_CREATE, codes::USER_VIEW]);

        let err = service
            .create_user(grant(&actor), &actor, request(vec![admin_role.id]))
            .await
            .unwrap_err();
        assert!(forbidden(&err, ROLE_ESCALATION), "{err:?}");
        assert!(service.user_repo.created.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn rejects_unknown_or_inactive_role() {
        let service = service(FakeUsers::default(), FakeRoles::default());
        let actor = Actor::System;

        let err = service
            .create_user(grant(&actor), &actor, request(vec![Uuid::now_v7()]))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(_)), "{err:?}");
    }

    // ---------------------------------------------------------------- gửi lại email kích hoạt

    fn resend_service(outcome: Option<UserEmailEnqueue>) -> Service {
        service(
            FakeUsers {
                resend_outcome: outcome,
                ..Default::default()
            },
            FakeRoles::default(),
        )
    }

    #[tokio::test]
    async fn resend_queues_activation_job_with_cooldown() {
        let service = resend_service(None);
        let actor = actor(&[codes::USER_CREATE]);
        let target = Uuid::now_v7();

        service
            .resend_activation_email(grant(&actor), &actor, target)
            .await
            .unwrap();

        let resent = service.user_repo.resent.lock().unwrap();
        let (user_id, expected, audit_actor, outbox, throttle) = &resent[0];
        assert_eq!(*user_id, target);
        assert_eq!(*expected, UserStatus::PendingPassword);
        assert_eq!(audit_actor, &actor.audit_id());
        // Admin: chỉ cooldown, không giới hạn theo ngày.
        assert_eq!(*throttle, ADMIN_EMAIL_THROTTLE);
        assert_eq!(throttle.max_per_day, None);
        assert_eq!(outbox.topic, topics::EMAIL_ACTIVATION);
        let job: ActivationEmailJob = serde_json::from_str(&outbox.payload).unwrap();
        assert_eq!(job.user_id, target);
    }

    #[tokio::test]
    async fn resend_maps_repo_outcomes_to_errors() {
        let actor = Actor::System;
        let cases = [
            (UserEmailEnqueue::NotFound, "NotFound"),
            (UserEmailEnqueue::WrongStatus, "Conflict"),
            (UserEmailEnqueue::TooSoon { retry_after_secs: 42 }, "TooManyRequests"),
        ];
        for (outcome, expected) in cases {
            let err = resend_service(Some(outcome))
                .resend_activation_email(grant(&actor), &actor, Uuid::now_v7())
                .await
                .unwrap_err();
            let ok = match (&err, expected) {
                (AppError::NotFound(_), "NotFound") | (AppError::Conflict(_), "Conflict") => true,
                (AppError::TooManyRequests { retry_after_secs, message }, "TooManyRequests") => {
                    *retry_after_secs == 42 && message.contains("42 giây")
                }
                _ => false,
            };
            assert!(ok, "{outcome:?} → {err:?}");
        }
    }

    // ---------------------------------------------------------------- danh sách / chi tiết

    #[tokio::test]
    async fn list_wraps_page_with_pagination_meta() {
        let service = service(FakeUsers::default(), FakeRoles::default());
        let actor = actor(&[codes::USER_VIEW]);
        let query: UserListQuery =
            serde_json::from_value(serde_json::json!({ "page": 2, "page_size": 20 })).unwrap();

        let page = service.list(grant(&actor), query).await.unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(
            (page.pagination.page, page.pagination.total, page.pagination.total_pages),
            (2, 41, 3)
        );
    }

    #[tokio::test]
    async fn get_missing_user_is_404() {
        let service = service(
            FakeUsers {
                change_outcome: Some(UserChange::NotFound),
                ..Default::default()
            },
            FakeRoles::default(),
        );
        let actor = actor(&[codes::USER_VIEW]);
        let err = service.get(grant(&actor), Uuid::now_v7()).await.unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");
    }

    // ---------------------------------------------------------------- sửa

    fn update_req(username: Option<&str>, role_ids: Option<Vec<Uuid>>) -> UpdateUserRequest {
        UpdateUserRequest {
            username: username.map(str::to_owned),
            role_ids,
        }
    }

    #[tokio::test]
    async fn update_validates_body() {
        let service = service(FakeUsers::default(), FakeRoles::default());
        let actor = actor(&[codes::USER_UPDATE]);
        let target = Uuid::now_v7();

        let err = service
            .update(grant(&actor), &actor, target, update_req(None, None))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == NOTHING_TO_UPDATE), "{err:?}");

        let err = service
            .update(grant(&actor), &actor, target, update_req(Some("   "), None))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == DISPLAY_NAME_REQUIRED), "{err:?}");
        assert!(service.user_repo.calls().is_empty());
    }

    #[tokio::test]
    async fn cannot_change_own_roles_but_can_rename_self() {
        let service = service(FakeUsers::default(), FakeRoles::default());
        let actor = actor(&[codes::USER_UPDATE]);
        let me = actor.user_id().unwrap();

        let err = service
            .update(grant(&actor), &actor, me, update_req(None, Some(vec![])))
            .await
            .unwrap_err();
        assert!(forbidden(&err, SELF_CHANGE_ROLES), "{err:?}");
        assert!(service.user_repo.calls().is_empty());

        service
            .update(grant(&actor), &actor, me, update_req(Some(" Tên mới "), None))
            .await
            .unwrap();
        let patches = service.user_repo.patches.lock().unwrap();
        assert_eq!(patches[0].username.as_deref(), Some("Tên mới"));
        assert!(patches[0].role_ids.is_none());
    }

    #[tokio::test]
    async fn lower_privileged_actor_cannot_touch_more_powerful_user() {
        let roles = FakeRoles {
            target_codes: vec![codes::USER_VIEW.into(), codes::ROLE_DELETE.into()],
            ..Default::default()
        };
        let service = service(FakeUsers::default(), roles);
        let actor = actor(&[
            codes::USER_VIEW,
            codes::USER_UPDATE,
            codes::USER_DEACTIVATE,
            codes::USER_DELETE,
        ]);
        let target = Uuid::now_v7();

        let err = service
            .update(grant(&actor), &actor, target, update_req(Some("X"), None))
            .await
            .unwrap_err();
        assert!(forbidden(&err, TARGET_TOO_POWERFUL), "{err:?}");
        let err = service
            .set_status(
                grant(&actor),
                &actor,
                target,
                UpdateUserStatusRequest {
                    status: TargetUserStatus::Deactivated,
                },
            )
            .await
            .unwrap_err();
        assert!(forbidden(&err, TARGET_TOO_POWERFUL), "{err:?}");
        let err = service
            .delete(grant(&actor), &actor, target)
            .await
            .unwrap_err();
        assert!(forbidden(&err, TARGET_TOO_POWERFUL), "{err:?}");
        assert!(service.user_repo.calls().is_empty());
    }

    #[tokio::test]
    async fn assigning_role_beyond_actor_is_forbidden() {
        let powerful = role(&[codes::ROLE_DELETE]);
        let service = service(FakeUsers::default(), roles(vec![powerful.clone()]));
        let actor = actor(&[codes::USER_UPDATE]);

        let err = service
            .update(
                grant(&actor),
                &actor,
                Uuid::now_v7(),
                update_req(None, Some(vec![powerful.id])),
            )
            .await
            .unwrap_err();
        assert!(forbidden(&err, ROLE_ESCALATION), "{err:?}");
        assert!(service.user_repo.calls().is_empty());
    }

    #[tokio::test]
    async fn role_change_invalidates_permission_cache_rename_does_not() {
        let viewer = role(&[codes::USER_VIEW]);
        let service = service(FakeUsers::default(), roles(vec![viewer.clone()]));
        let actor = actor(&[codes::USER_UPDATE, codes::USER_VIEW]);
        let target = Uuid::now_v7();

        service
            .update(grant(&actor), &actor, target, update_req(Some("A"), None))
            .await
            .unwrap();
        assert!(service.perm_cache.invalidated().is_empty());

        service
            .update(
                grant(&actor),
                &actor,
                target,
                update_req(None, Some(vec![viewer.id, viewer.id])),
            )
            .await
            .unwrap();
        assert_eq!(service.perm_cache.invalidated(), [target]);
        let patches = service.user_repo.patches.lock().unwrap();
        assert_eq!(patches[1].role_ids, Some(vec![viewer.id]));
    }

    #[tokio::test]
    async fn last_super_admin_is_conflict() {
        let service = service(
            FakeUsers {
                change_outcome: Some(UserChange::LastSuperAdmin),
                ..Default::default()
            },
            FakeRoles::default(),
        );
        let actor = Actor::System;
        let err = service
            .update(
                grant(&actor),
                &actor,
                Uuid::now_v7(),
                update_req(None, Some(vec![])),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m == LAST_SUPER_ADMIN), "{err:?}");
    }

    // ---------------------------------------------------------------- trạng thái / xoá

    fn deactivate() -> UpdateUserStatusRequest {
        UpdateUserStatusRequest {
            status: TargetUserStatus::Deactivated,
        }
    }

    #[tokio::test]
    async fn cannot_change_own_status_or_delete_self() {
        let service = service(FakeUsers::default(), FakeRoles::default());
        let actor = actor(&[codes::USER_DEACTIVATE, codes::USER_DELETE]);
        let me = actor.user_id().unwrap();

        let err = service
            .set_status(grant(&actor), &actor, me, deactivate())
            .await
            .unwrap_err();
        assert!(forbidden(&err, SELF_CHANGE_STATUS), "{err:?}");
        let err = service.delete(grant(&actor), &actor, me).await.unwrap_err();
        assert!(forbidden(&err, SELF_DELETE), "{err:?}");
        assert!(service.user_repo.calls().is_empty());
    }

    #[tokio::test]
    async fn status_conflicts_have_specific_messages() {
        let cases = [
            (UserStatus::PendingPassword, PENDING_CANNOT_CHANGE_STATUS),
            (UserStatus::Deactivated, ALREADY_IN_STATUS),
        ];
        for (current, msg) in cases {
            let service = service(
                FakeUsers {
                    change_outcome: Some(UserChange::WrongStatus { current }),
                    ..Default::default()
                },
                FakeRoles::default(),
            );
            let actor = Actor::System;
            let err = service
                .set_status(grant(&actor), &actor, Uuid::now_v7(), deactivate())
                .await
                .unwrap_err();
            assert!(matches!(&err, AppError::Conflict(m) if m == msg), "{err:?}");
        }
    }

    #[tokio::test]
    async fn deactivate_returns_revoked_sessions() {
        let service = service(FakeUsers::default(), FakeRoles::default());
        let actor = Actor::System;
        let changed = service
            .set_status(grant(&actor), &actor, Uuid::now_v7(), deactivate())
            .await
            .unwrap();
        assert_eq!(changed.revoked_sessions.len(), 1);
    }

    #[tokio::test]
    async fn delete_returns_revoked_sessions_and_forgets_permissions() {
        let ok = service(FakeUsers::default(), FakeRoles::default());
        let actor = actor(&[codes::USER_DELETE]);
        let target = Uuid::now_v7();

        let revoked = ok.delete(grant(&actor), &actor, target).await.unwrap();
        assert_eq!(revoked.len(), 2);
        assert_eq!(ok.perm_cache.invalidated(), [target]);

        let missing = service(
            FakeUsers {
                change_outcome: Some(UserChange::NotFound),
                ..Default::default()
            },
            FakeRoles::default(),
        );
        let err = missing.delete(grant(&actor), &actor, target).await.unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");
    }
}
