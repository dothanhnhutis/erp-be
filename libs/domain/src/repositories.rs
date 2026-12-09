pub mod bom;
pub mod goods_receipt;
pub mod inventory_period;
pub mod item;
pub mod item_file;
pub mod lot_cost;
pub mod notification;
pub mod package;
pub mod production;
pub mod purchasing;
pub mod scheduled_job;
pub mod stock;
pub mod stock_adjustment;
pub mod stock_alert;
pub mod stock_count;
pub mod stock_issue;
pub mod stock_opening;
pub mod stock_transfer;
pub mod vendor_invoice;
pub mod warehouse;

use chrono::{DateTime, Utc};

use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        password_token::PasswordTokenKind,
        purchase_order::UserRef,
        role::{RoleRecord, RoleStatus},
        session::{NewSession, Session},
        user::{NewPendingUser, User, UserStatus},
    },
    errors::DomainError,
    outbox::OutboxMessage,
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
};

/// Tên khoá ngoại user_roles → roles. Repo trả lỗi này cả khi role không còn
/// gán được (bị vô hiệu hoá/xoá giữa lúc kiểm tra và lúc ghi) để application dịch một chỗ.
pub const FK_USER_ROLES_ROLE: &str = "fk_user_roles_role_id";

/// Tên khoá ngoại role_permissions → permissions. Repo trả lỗi này khi có mã quyền không tồn tại.
pub const FK_ROLE_PERMISSIONS_PERMISSION: &str = "fk_role_permissions_permission_id";

/// Ràng buộc (trigger) bảo vệ vai trò hệ thống: không xoá / vô hiệu hoá / đổi code.
pub const CHK_ROLES_SYSTEM_PROTECTED: &str = "chk_roles_system_protected";

/// Danh sách "vai trò được gán" (`role_grantable_roles`): không trỏ chính nó, không trỏ vai trò
/// hệ thống, không tạo vòng (trigger), vai trò được gán phải tồn tại.
pub const CHK_ROLE_GRANTABLE_ROLES_NOT_SELF: &str = "chk_role_grantable_roles_not_self";
pub const CHK_ROLE_GRANTABLE_ROLES_NOT_SYSTEM: &str = "chk_role_grantable_roles_not_system";
pub const CHK_ROLE_GRANTABLE_ROLES_ACYCLIC: &str = "chk_role_grantable_roles_acyclic";
pub const FK_ROLE_GRANTABLE_ROLES_GRANTABLE: &str = "fk_role_grantable_roles_grantable_role_id";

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

    /// Số vượt độ chính xác của cột `NUMERIC` (SQLSTATE 22003), vd tổng tiền do trigger cộng dồn.
    #[error("giá trị số vượt giới hạn")]
    NumericOverflow,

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

    /// Một transaction: tạo user PENDING_PASSWORD, gán role (chỉ role ACTIVE)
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
    UpdatedAt,
    Email,
    /// User chưa kích hoạt chưa có tên → luôn ở cuối, bất kể hướng.
    Username,
    /// Thứ tự nghiệp vụ: ACTIVE → PENDING_PASSWORD → DEACTIVATED.
    Status,
}

impl SortField for UserSort {
    fn default_order(self) -> SortOrder {
        match self {
            UserSort::CreatedAt | UserSort::UpdatedAt => SortOrder::Desc,
            UserSort::Email | UserSort::Username | UserSort::Status => SortOrder::Asc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UserFilter {
    /// Tìm theo email hoặc tên hiển thị (chứa chuỗi, không phân biệt hoa thường). Đã trim.
    pub q: Option<String>,
    pub status: Option<UserStatus>,
    /// Chỉ user đang được gán vai trò này.
    pub role_id: Option<Uuid>,
    /// Theo độ ưu tiên; tầng application luôn điền ít nhất 1 khoá.
    pub sort: Vec<SortKey<UserSort>>,
}

/// Vai trò mà user đang được gán.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleRef {
    pub id: Uuid,
    pub name: String,
    pub code: Option<String>,
}

/// Vai trò user đang giữ kèm ai gán, gán lúc nào.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignedRole {
    pub id: Uuid,
    pub name: String,
    pub code: Option<String>,
    pub granted_at: DateTime<Utc>,
    /// `None` = gán trước khi có cột `granted_by`, hoặc do hệ thống (seeder).
    pub granted_by: Option<UserRef>,
}

#[derive(Debug, Clone)]
pub struct UserWithRoles {
    pub user: User,
    /// Sắp theo tên.
    pub roles: Vec<AssignedRole>,
    pub avatar: Option<AvatarRef>,
}

/// Thay đổi do admin gửi. `None` = giữ nguyên.
#[derive(Debug, Clone, Default)]
pub struct UserPatch {
    /// Đã trim, không rỗng.
    pub username: Option<String>,
    /// Thay toàn bộ vai trò (đã loại trùng). Repo chỉ xoá vai trò bị bỏ và thêm vai trò mới
    /// (vai trò giữ nguyên không đổi người gán / thời điểm gán); chỉ vai trò mới phải còn gán được.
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
    /// Chỉ user chưa xoá. Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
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
// Tài khoản của tôi (user tự thao tác; audit ghi chính user)
// ==========================================================

pub trait AccountRepo: Send + Sync {
    /// Đổi tên hiển thị. `None` nếu user không còn ACTIVE (bị vô hiệu hoá / xoá giữa chừng).
    fn update_username(
        &self,
        user_id: Uuid,
        username: &str,
    ) -> impl Future<Output = Result<Option<User>, RepoError>> + Send;

    /// Một transaction: đổi mật khẩu NẾU hash hiện tại vẫn là `expected_hash` và user còn ACTIVE
    /// → vô hiệu mọi link kích hoạt / đặt lại mật khẩu → thu hồi mọi phiên trừ `keep_session`
    /// (`FORCED`) → ghi `outbox` (email báo đã đổi mật khẩu).
    /// Trả id các phiên vừa thu hồi; `None` nếu mật khẩu vừa bị đổi ở nơi khác.
    fn change_password(
        &self,
        user_id: Uuid,
        expected_hash: &str,
        new_hash: &str,
        keep_session: Uuid,
        outbox: OutboxMessage,
    ) -> impl Future<Output = Result<Option<Vec<Uuid>>, RepoError>> + Send;

    /// Các role ĐANG ACTIVE của user (khớp tập quyền đang có hiệu lực), theo tên rồi id.
    fn active_roles(
        &self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Vec<RoleRef>, RepoError>> + Send;
}

// ==========================================================
// Avatar (bucket public)
// ==========================================================

/// Tên object trong thư mục của một avatar: `{destination}/{tên}`.
pub const AVATAR_MAIN_FILE: &str = "512.jpg";
pub const AVATAR_THUMB_FILE: &str = "128.jpg";

/// Avatar đang dùng của user. `destination` = `avatars/{user_id}/{file_id}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvatarRef {
    pub file_id: Uuid,
    pub destination: String,
}

impl AvatarRef {
    pub fn main_key(&self) -> String {
        format!("{}/{AVATAR_MAIN_FILE}", self.destination)
    }

    pub fn thumb_key(&self) -> String {
        format!("{}/{AVATAR_THUMB_FILE}", self.destination)
    }
}

/// Avatar vừa upload xong lên storage, chờ ghi DB.
#[derive(Debug, Clone)]
pub struct NewAvatar {
    pub file_id: Uuid,
    pub destination: String,
    /// Tên file người dùng upload (chỉ để tra cứu).
    pub original_name: String,
    pub mime_type: &'static str,
    /// Kích thước ảnh chính (byte).
    pub size: i64,
    /// Cạnh ảnh chính (px, ảnh vuông).
    pub side: i32,
}

pub trait AvatarRepo: Send + Sync {
    /// Avatar đang dùng (chưa xoá) của user.
    fn current(&self, user_id: Uuid)
    -> impl Future<Output = Result<Option<AvatarRef>, RepoError>> + Send;

    /// Một transaction (khoá dòng user; user phải ACTIVE): xoá mềm avatar đang dùng (nếu có) →
    /// ghi `files` (PUBLIC) + `user_avatars` mới → xếp job xoá object ảnh cũ, chạy sau
    /// `cleanup_delay_secs`. Upload song song: transaction sau thay ảnh của transaction trước.
    /// `false` nếu user không còn ACTIVE (không ghi gì).
    fn replace(
        &self,
        user_id: Uuid,
        avatar: NewAvatar,
        cleanup_delay_secs: u32,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    /// Xoá mềm avatar đang dùng + xếp job xoá object. `false` nếu user không có avatar.
    fn remove(
        &self,
        user_id: Uuid,
        cleanup_delay_secs: u32,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}

// ==========================================================
// Quản trị vai trò
// ==========================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleSort {
    Name,
    CreatedAt,
    UpdatedAt,
    /// ACTIVE → DEACTIVATED.
    Status,
    /// Số user (chưa xoá) đang được gán.
    UserCount,
    PermissionCount,
}

impl SortField for RoleSort {
    fn default_order(self) -> SortOrder {
        match self {
            RoleSort::Name | RoleSort::Status => SortOrder::Asc,
            RoleSort::CreatedAt
            | RoleSort::UpdatedAt
            | RoleSort::UserCount
            | RoleSort::PermissionCount => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RoleFilter {
    /// Tìm theo tên (chứa chuỗi, không phân biệt hoa thường). Đã trim.
    pub q: Option<String>,
    pub status: Option<RoleStatus>,
    /// Theo độ ưu tiên; tầng application luôn điền ít nhất 1 khoá.
    pub sort: Vec<SortKey<RoleSort>>,
}

#[derive(Debug, Clone)]
pub struct NewRole {
    pub name: String,
    pub description: String,
    /// Đã loại trùng.
    pub permission_codes: Vec<String>,
    /// Vai trò mà người giữ vai trò này được gán cho người khác. Đã loại trùng.
    pub grantable_role_ids: Vec<Uuid>,
}

/// `None` = giữ nguyên. `permission_codes` / `grantable_role_ids` thay toàn bộ.
#[derive(Debug, Clone, Default)]
pub struct RolePatch {
    pub name: Option<String>,
    pub description: Option<String>,
    pub status: Option<RoleStatus>,
    pub permission_codes: Option<Vec<String>>,
    pub grantable_role_ids: Option<Vec<Uuid>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleDeletion {
    Deleted,
    NotFound,
    /// Vai trò hệ thống không xoá được.
    System,
    /// Còn `users` người dùng (chưa xoá) đang được gán.
    InUse { users: u64 },
    /// Bảng khác còn trỏ tới vai trò (khoá ngoại chặn xoá).
    Referenced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionInfo {
    pub code: String,
    pub description: String,
}

pub trait RoleAdminRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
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

    /// `None` nếu không tồn tại. Vai trò hệ thống bị DB chặn đổi trạng thái →
    /// `CheckViolation(CHK_ROLES_SYSTEM_PROTECTED)`.
    fn update(
        &self,
        id: Uuid,
        patch: RolePatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<RoleRecord>, RepoError>> + Send;

    /// Xoá thật (lịch sử còn trong audit_logs). Khoá dòng role, đếm user (chưa xoá) đang được
    /// gán; không còn ai thì xoá role cùng `role_permissions` và lượt gán của user đã xoá mềm.
    fn delete(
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

    /// Phiên còn sống (chưa thu hồi, chưa hết hạn trượt / tuyệt đối) của user,
    /// dùng gần nhất trước.
    fn list_active_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<Session>, RepoError>> + Send;

    /// Thu hồi một phiên còn sống CỦA `user_id`. `false` nếu phiên không thuộc user,
    /// đã thu hồi hoặc hết hạn.
    fn revoke_for_user(
        &self,
        user_id: uuid::Uuid,
        session_id: uuid::Uuid,
        reason: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    /// Thu hồi mọi phiên còn sống của user, trừ `except`. Trả id các phiên vừa thu hồi.
    fn revoke_all_for_user(
        &self,
        user_id: uuid::Uuid,
        except: Option<uuid::Uuid>,
        reason: &str,
    ) -> impl Future<Output = Result<Vec<uuid::Uuid>, RepoError>> + Send;
}

/// `revoke_reason` của phiên (khớp CHECK `chk_revoke_reason`).
pub mod revoke_reason {
    /// User tự đăng xuất phiên hiện tại.
    pub const LOGOUT: &str = "LOGOUT";
    /// Bị buộc đăng xuất: đổi / đặt lại mật khẩu, bị khoá / xoá, admin thu hồi.
    pub const FORCED: &str = "FORCED";
    /// User tự thu hồi phiên trên thiết bị khác.
    pub const USER: &str = "USER";
}

pub trait RoleRepo: Send + Sync {
    /// Mã permission của một user (JOIN user_roles→role_permissions→permissions),
    /// chỉ tính role đang ACTIVE.
    fn find_permission_codes_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<String>, RepoError>> + Send;

    /// User có vai trò hệ thống `SUPER_ADMIN` (đang ACTIVE) hay không.
    fn is_super_admin(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    /// Vai trò user này gán được cho người khác: đi từ các vai trò ACTIVE user đang giữ theo cạnh
    /// `role_grantable_roles`, bắc cầu (vai trò trung gian không cần ACTIVE). Không gồm Super Admin
    /// bao trùm — tầng gọi kiểm `is_super_admin` riêng.
    fn find_grantable_role_ids(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<uuid::Uuid>, RepoError>> + Send;

    /// Mọi vai trò user đang giữ (kể cả vai trò đã ngưng).
    fn find_role_ids_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<uuid::Uuid>, RepoError>> + Send;

    /// Vai trò ACTIVE để chọn khi gán, theo tên rồi id. `only = None` → mọi vai trò ACTIVE.
    fn list_active_roles(
        &self,
        only: Option<&[uuid::Uuid]>,
    ) -> impl Future<Output = Result<Vec<RoleOption>, RepoError>> + Send;

    /// Các role trong `ids` còn gán được (tồn tại, ACTIVE) kèm mã permission của từng role.
    /// Id không tồn tại / không gán được sẽ vắng mặt trong kết quả.
    fn find_assignable(
        &self,
        ids: &[uuid::Uuid],
    ) -> impl Future<Output = Result<Vec<AssignableRole>, RepoError>> + Send;
}

/// Vai trò để chọn khi gán (không kèm quyền chi tiết).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleOption {
    pub id: uuid::Uuid,
    pub name: String,
    pub description: String,
    pub code: Option<String>,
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
