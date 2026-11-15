use chrono::{DateTime, Utc};

use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        password_token::PasswordTokenKind,
        role::{RoleRecord, RoleStatus},
        session::{NewSession, Session},
        user::{NewPendingUser, User, UserStatus},
    },
    errors::DomainError,
    outbox::OutboxMessage,
    pagination::{PageRequest, Paged, SortOrder},
};

/// Tên khoá ngoại user_roles → roles. Repo trả lỗi này cả khi role không còn
/// gán được (bị vô hiệu hoá/xoá giữa lúc kiểm tra và lúc ghi) để application dịch một chỗ.
pub const FK_USER_ROLES_ROLE: &str = "fk_user_roles_role_id";

/// Tên khoá ngoại role_permissions → permissions. Repo trả lỗi này khi có mã quyền không tồn tại.
pub const FK_ROLE_PERMISSIONS_PERMISSION: &str = "fk_role_permissions_permission_id";

/// Ràng buộc (trigger) bảo vệ vai trò hệ thống: không xoá / vô hiệu hoá / đổi code.
pub const CHK_ROLES_SYSTEM_PROTECTED: &str = "chk_roles_system_protected";

#[derive(thiserror::Error, Debug)]
pub enum RepoError {
    #[error("không tìm thấy")]
    NotFound,

    #[error("vi phạm unique: {0}")]
    UniqueViolation(String), // mang tên constraint, để application tự dịch message

    #[error("vi phạm khóa ngoại: {0}")]
    ForeignKeyViolation(String),

    #[error("vi phạm ràng buộc kiểm tra: {0}")]
    CheckViolation(String), // mang tên constraint, vd CHK_ROLES_SYSTEM_PROTECTED

    #[error("dữ liệu không hợp lệ: {0}")]
    Mapping(#[from] DomainError), // row -> entity fail (vd InvalidUserStatus)

    #[error(transparent)]
    Unexpected(#[from] Box<dyn std::error::Error + Send + Sync + 'static>),
}

pub trait UserRepo {
    fn find_by_email(
        &self,
        email: &str,
    ) -> impl Future<Output = Result<Option<User>, RepoError>> + Send;

    fn find_by_id(
        &self,
        id: uuid::Uuid,
    ) -> impl Future<Output = Result<Option<User>, RepoError>> + Send;

    /// Một transaction: tạo user PENDING_PASSWORD, gán role (chỉ role ACTIVE, chưa xoá)
    /// và ghi `outbox`. `actor` ghi vào audit (`ich_app.current_user_id`).
    ///
    /// - Role không còn gán được → `RepoError::ForeignKeyViolation(FK_USER_ROLES_ROLE)`.
    /// - Email trùng → `RepoError::UniqueViolation("idx_users_email_unique")`.
    fn create_pending(
        &self,
        user: NewPendingUser,
        actor: &str,
        outbox: OutboxMessage,
    ) -> impl Future<Output = Result<User, RepoError>> + Send;

    /// Một transaction (khoá dòng user): xếp job gửi email (`outbox`) cho user đang ở trạng thái
    /// `expected`, trừ khi bị `throttle` chặn (đếm các job cùng topic của user này trong outbox).
    fn enqueue_user_email(
        &self,
        user_id: uuid::Uuid,
        expected: UserStatus,
        actor: &str,
        outbox: OutboxMessage,
        throttle: EmailThrottle,
    ) -> impl Future<Output = Result<UserEmailEnqueue, RepoError>> + Send;
}

/// Giới hạn tần suất xếp email cho một user, tính riêng theo topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmailThrottle {
    /// Khoảng tối thiểu giữa 2 lần xếp (giây). Phải nhỏ hơn 24 giờ.
    pub min_interval_secs: i64,
    /// Tối đa bao nhiêu lần trong 24 giờ gần nhất (cửa sổ trượt). `None` = không giới hạn.
    pub max_per_day: Option<i64>,
}

/// Kết quả xếp email cho user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserEmailEnqueue {
    Enqueued,
    /// User không tồn tại hoặc đã xoá mềm.
    NotFound,
    /// User không ở trạng thái `expected` (vd đã kích hoạt, bị vô hiệu hoá).
    WrongStatus,
    /// Bị throttle chặn; thử lại sau `retry_after_secs` giây.
    TooSoon { retry_after_secs: u64 },
}

// ==========================================================
// Quản trị người dùng
// ==========================================================

/// Cột được phép sắp xếp danh sách user (ánh xạ sang fragment SQL tĩnh ở repo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserSort {
    CreatedAt,
    Email,
    Username,
}

#[derive(Debug, Clone)]
pub struct UserFilter {
    /// Tìm theo email hoặc tên hiển thị (chứa chuỗi, không phân biệt hoa thường). Đã trim.
    pub q: Option<String>,
    pub status: Option<UserStatus>,
    /// Chỉ user đang được gán vai trò này.
    pub role_id: Option<Uuid>,
    pub sort: UserSort,
    pub order: SortOrder,
}

/// Vai trò (chưa xoá) mà user đang được gán.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleRef {
    pub id: Uuid,
    pub name: String,
    pub code: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UserWithRoles {
    pub user: User,
    /// Sắp theo tên.
    pub roles: Vec<RoleRef>,
}

/// Thay đổi do admin gửi. `None` = giữ nguyên.
#[derive(Debug, Clone, Default)]
pub struct UserPatch {
    /// Đã trim, không rỗng.
    pub username: Option<String>,
    /// Thay toàn bộ vai trò (đã loại trùng).
    pub role_ids: Option<Vec<Uuid>>,
}

/// User vừa đổi trạng thái / bị xoá: các phiên vừa bị thu hồi trong DB (để tầng gọi xoá cache).
#[derive(Debug, Clone)]
pub struct UserMutation {
    pub user: UserWithRoles,
    pub revoked_sessions: Vec<Uuid>,
}

/// Kết quả thao tác quản trị trên một user.
#[derive(Debug, Clone)]
pub enum UserChange<T> {
    Done(T),
    /// Không tồn tại hoặc đã xoá mềm.
    NotFound,
    /// Không chuyển được từ trạng thái hiện tại sang trạng thái yêu cầu.
    WrongStatus { current: UserStatus },
    /// Thao tác sẽ làm hệ thống không còn Super Admin nào đang hoạt động → đã rollback.
    LastSuperAdmin,
}

/// Thao tác ghi đều trong 1 transaction, khoá dòng role `SUPER_ADMIN` rồi dòng user để chạy
/// tuần tự và đảm bảo luôn còn ít nhất 1 Super Admin đang hoạt động. `actor` ghi vào audit.
pub trait UserAdminRepo: Send + Sync {
    /// Chỉ user chưa xoá. Thứ tự: `sort order`, rồi `id` cùng chiều.
    fn list(
        &self,
        filter: &UserFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<UserWithRoles>, RepoError>> + Send;

    fn find_with_roles(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<UserWithRoles>, RepoError>> + Send;

    /// Vai trò không còn gán được → `RepoError::ForeignKeyViolation(FK_USER_ROLES_ROLE)`.
    fn update(
        &self,
        id: Uuid,
        patch: UserPatch,
        actor: &str,
    ) -> impl Future<Output = Result<UserChange<UserWithRoles>, RepoError>> + Send;

    /// `Active` ↔ `Deactivated`. Vô hiệu hoá: thu hồi mọi phiên + vô hiệu token kích hoạt/đặt lại.
    fn set_status(
        &self,
        id: Uuid,
        status: UserStatus,
        actor: &str,
    ) -> impl Future<Output = Result<UserChange<UserMutation>, RepoError>> + Send;

    /// Xoá mềm: đặt `deleted_at`, thu hồi mọi phiên + token. Trả id các phiên đã thu hồi.
    fn soft_delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<UserChange<Vec<Uuid>>, RepoError>> + Send;
}

// ==========================================================
// Quản trị vai trò
// ==========================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleSort {
    Name,
    CreatedAt,
}

#[derive(Debug, Clone)]
pub struct RoleFilter {
    /// Tìm theo tên (chứa chuỗi, không phân biệt hoa thường). Đã trim.
    pub q: Option<String>,
    pub status: Option<RoleStatus>,
    pub sort: RoleSort,
    pub order: SortOrder,
}

#[derive(Debug, Clone)]
pub struct NewRole {
    pub name: String,
    pub description: String,
    /// Đã loại trùng.
    pub permission_codes: Vec<String>,
}

/// `None` = giữ nguyên. `permission_codes` thay toàn bộ tập quyền.
#[derive(Debug, Clone, Default)]
pub struct RolePatch {
    pub name: Option<String>,
    pub description: Option<String>,
    pub status: Option<RoleStatus>,
    pub permission_codes: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleDeletion {
    Deleted,
    NotFound,
    /// Vai trò hệ thống không xoá được.
    System,
    /// Còn `users` người dùng (chưa xoá) đang được gán.
    InUse { users: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionInfo {
    pub code: String,
    pub description: String,
}

pub trait RoleAdminRepo: Send + Sync {
    /// Chỉ vai trò chưa xoá. Thứ tự: `sort order`, rồi `id` cùng chiều.
    fn list(
        &self,
        filter: &RoleFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<RoleRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<RoleRecord>, RepoError>> + Send;

    /// Tên trùng → `UniqueViolation("uq_roles_name")`;
    /// mã quyền không tồn tại → `ForeignKeyViolation(FK_ROLE_PERMISSIONS_PERMISSION)`.
    fn create(
        &self,
        role: NewRole,
        actor: &str,
    ) -> impl Future<Output = Result<RoleRecord, RepoError>> + Send;

    /// `None` nếu không tồn tại / đã xoá. Vai trò hệ thống bị DB chặn đổi trạng thái →
    /// `CheckViolation(CHK_ROLES_SYSTEM_PROTECTED)`.
    fn update(
        &self,
        id: Uuid,
        patch: RolePatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<RoleRecord>, RepoError>> + Send;

    /// Khoá dòng role, đếm user (chưa xoá) đang dùng, rồi mới đặt `deleted_at`.
    fn soft_delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<RoleDeletion, RepoError>> + Send;

    /// Danh mục quyền (bảng `permissions`), sắp theo mã.
    fn list_permissions(&self) -> impl Future<Output = Result<Vec<PermissionInfo>, RepoError>> + Send;
}

pub trait SessionRepo {
    fn create(
        &self,
        payload: NewSession,
    ) -> impl Future<Output = Result<Session, RepoError>> + Send;

    fn find_by_id(
        &self,
        id: uuid::Uuid,
    ) -> impl Future<Output = Result<Option<Session>, RepoError>> + Send;

    fn touch_last_seen(
        &self,
        id: uuid::Uuid,
        last_seen_at: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn revoke(
        &self,
        id: uuid::Uuid,
        reason: &str,
    ) -> impl Future<Output = Result<(), RepoError>> + Send;

    fn rotate(
        &self,
        id: uuid::Uuid,
        old_hash: &str,
        new_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<Session>, RepoError>> + Send;

    /// Id các phiên chưa thu hồi, chưa hết hạn của user (vd để làm mới cache khi admin sửa user).
    fn active_ids_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<uuid::Uuid>, RepoError>> + Send;
}

pub trait RoleRepo: Send + Sync {
    /// Mã permission của một user (JOIN user_roles→role_permissions→permissions),
    /// chỉ tính role đang ACTIVE và chưa xoá mềm.
    fn find_permission_codes_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<String>, RepoError>> + Send;

    /// Các role trong `ids` còn gán được (ACTIVE, chưa xoá mềm) kèm mã permission của từng role.
    /// Id không tồn tại / không gán được sẽ vắng mặt trong kết quả.
    fn find_assignable(
        &self,
        ids: &[uuid::Uuid],
    ) -> impl Future<Output = Result<Vec<AssignableRole>, RepoError>> + Send;
}

#[derive(Debug, Clone)]
pub struct AssignableRole {
    pub id: uuid::Uuid,
    pub permission_codes: Vec<String>,
}

/// Token đặt mật khẩu (bảng `password_tokens`). Chỉ lưu `token_hash` = sha256(raw).
pub trait PasswordTokenRepo: Send + Sync {
    /// Tạo token `kind` cho user đang ở `kind.required_user_status()`.
    /// `false` nếu user không tồn tại / không còn ở trạng thái đó.
    fn issue(
        &self,
        kind: PasswordTokenKind,
        user_id: uuid::Uuid,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    /// User mà token `kind` này còn dùng được (chưa dùng, chưa hết hạn, user đúng trạng thái).
    /// Dùng cho trang mở từ link email (điền sẵn email) và kiểm tra rẻ trước khi hash mật khẩu.
    fn find_user_by_token(
        &self,
        kind: PasswordTokenKind,
        token_hash: &str,
    ) -> impl Future<Output = Result<Option<User>, RepoError>> + Send;

    /// Một transaction: dùng token INIT → đặt mật khẩu + tên hiển thị, user → ACTIVE
    /// → vô hiệu các token INIT khác.
    /// `false` nếu token sai / đã dùng / hết hạn, hoặc user không còn PENDING_PASSWORD.
    fn activate_with_init_token(
        &self,
        token_hash: &str,
        password_hash: &str,
        username: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    /// Một transaction: dùng token RESET_PASSWORD của `user_id` → đổi mật khẩu → vô hiệu mọi
    /// token reset khác → thu hồi mọi phiên đăng nhập → ghi `outbox` (email báo đã đổi mật khẩu).
    /// Trả id các phiên vừa thu hồi (để xoá cache); `None` nếu token sai / đã dùng / hết hạn /
    /// không thuộc `user_id`, hoặc user không còn ACTIVE.
    fn reset_password_with_token(
        &self,
        token_hash: &str,
        user_id: uuid::Uuid,
        password_hash: &str,
        outbox: OutboxMessage,
    ) -> impl Future<Output = Result<Option<Vec<uuid::Uuid>>, RepoError>> + Send;
}
