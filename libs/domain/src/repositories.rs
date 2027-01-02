pub mod audit_log;
pub mod bom;
pub mod customer_invoice;
pub mod customer_receipt;
pub mod customer_return;
pub mod delivery;
pub mod dossier;
pub mod goods_receipt;
pub mod inventory_period;
pub mod item;
pub mod item_file;
pub mod item_price;
pub mod lot_cost;
pub mod material_receipt;
pub mod notification;
pub mod operation_mode;
pub mod package;
pub mod payable;
pub mod production;
pub mod production_plan;
pub mod purchasing;
pub mod receivable;
pub mod sales;
pub mod scheduled_job;
pub mod stock;
pub mod stock_adjustment;
pub mod stock_alert;
pub mod stock_count;
pub mod stock_issue;
pub mod stock_opening;
pub mod stock_transfer;
pub mod vendor_invoice;
pub mod vendor_payment;
pub mod warehouse;
pub mod weighing;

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

pub const FK_USER_ROLES_ROLE: &str = "fk_user_roles_role_id";

pub const FK_ROLE_PERMISSIONS_PERMISSION: &str = "fk_role_permissions_permission_id";

pub const CHK_ROLES_SYSTEM_PROTECTED: &str = "chk_roles_system_protected";

pub const CHK_ROLE_GRANTABLE_ROLES_NOT_SELF: &str = "chk_role_grantable_roles_not_self";
pub const CHK_ROLE_GRANTABLE_ROLES_NOT_SYSTEM: &str = "chk_role_grantable_roles_not_system";
pub const CHK_ROLE_GRANTABLE_ROLES_ACYCLIC: &str = "chk_role_grantable_roles_acyclic";
pub const FK_ROLE_GRANTABLE_ROLES_GRANTABLE: &str = "fk_role_grantable_roles_grantable_role_id";

#[derive(thiserror::Error, Debug)]
pub enum RepoError {
    #[error("không tìm thấy")]
    NotFound,

    #[error("vi phạm unique: {0}")]
    UniqueViolation(String),

    #[error("vi phạm khóa ngoại: {0}")]
    ForeignKeyViolation(String),

    #[error("vi phạm ràng buộc kiểm tra: {0}")]
    CheckViolation(String),

    #[error("giá trị số vượt giới hạn")]
    NumericOverflow,

    #[error("dữ liệu không hợp lệ: {0}")]
    Mapping(#[from] DomainError),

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

    fn create_pending(
        &self,
        user: NewPendingUser,
        actor: &str,
        outbox: OutboxMessage,
    ) -> impl Future<Output = Result<User, RepoError>> + Send;

    fn enqueue_user_email(
        &self,
        user_id: uuid::Uuid,
        expected: UserStatus,
        actor: &str,
        outbox: OutboxMessage,
        throttle: EmailThrottle,
    ) -> impl Future<Output = Result<UserEmailEnqueue, RepoError>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmailThrottle {
    pub min_interval_secs: i64,
    pub max_per_day: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserEmailEnqueue {
    Enqueued,
    NotFound,
    WrongStatus,
    TooSoon { retry_after_secs: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserSort {
    CreatedAt,
    UpdatedAt,
    Email,
    Username,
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
    pub q: Option<String>,
    pub status: Option<UserStatus>,
    pub role_id: Option<Uuid>,
    pub sort: Vec<SortKey<UserSort>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleRef {
    pub id: Uuid,
    pub name: String,
    pub code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignedRole {
    pub id: Uuid,
    pub name: String,
    pub code: Option<String>,
    pub granted_at: DateTime<Utc>,
    pub granted_by: Option<UserRef>,
}

#[derive(Debug, Clone)]
pub struct UserWithRoles {
    pub user: User,
    pub roles: Vec<AssignedRole>,
    pub avatar: Option<AvatarRef>,
}

#[derive(Debug, Clone, Default)]
pub struct UserPatch {
    pub username: Option<String>,
    pub role_ids: Option<Vec<Uuid>>,
}

#[derive(Debug, Clone)]
pub struct UserMutation {
    pub user: UserWithRoles,
    pub revoked_sessions: Vec<Uuid>,
}

#[derive(Debug, Clone)]
pub enum UserChange<T> {
    Done(T),
    NotFound,
    WrongStatus { current: UserStatus },
    LastSuperAdmin,
}

pub trait UserAdminRepo: Send + Sync {
    fn list(
        &self,
        filter: &UserFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<UserWithRoles>, RepoError>> + Send;

    fn find_with_roles(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<UserWithRoles>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: UserPatch,
        actor: &str,
    ) -> impl Future<Output = Result<UserChange<UserWithRoles>, RepoError>> + Send;

    fn set_status(
        &self,
        id: Uuid,
        status: UserStatus,
        actor: &str,
    ) -> impl Future<Output = Result<UserChange<UserMutation>, RepoError>> + Send;

    fn soft_delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<UserChange<Vec<Uuid>>, RepoError>> + Send;
}

pub trait AccountRepo: Send + Sync {
    fn update_username(
        &self,
        user_id: Uuid,
        username: &str,
    ) -> impl Future<Output = Result<Option<User>, RepoError>> + Send;

    fn change_password(
        &self,
        user_id: Uuid,
        expected_hash: &str,
        new_hash: &str,
        keep_session: Uuid,
        outbox: OutboxMessage,
    ) -> impl Future<Output = Result<Option<Vec<Uuid>>, RepoError>> + Send;

    fn active_roles(
        &self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Vec<RoleRef>, RepoError>> + Send;
}

pub const AVATAR_MAIN_FILE: &str = "512.jpg";
pub const AVATAR_THUMB_FILE: &str = "128.jpg";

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

#[derive(Debug, Clone)]
pub struct NewAvatar {
    pub file_id: Uuid,
    pub destination: String,
    pub original_name: String,
    pub mime_type: &'static str,
    pub size: i64,
    pub side: i32,
}

pub trait AvatarRepo: Send + Sync {
    fn current(
        &self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Option<AvatarRef>, RepoError>> + Send;

    fn replace(
        &self,
        user_id: Uuid,
        avatar: NewAvatar,
        cleanup_delay_secs: u32,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn remove(
        &self,
        user_id: Uuid,
        cleanup_delay_secs: u32,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleSort {
    Name,
    CreatedAt,
    UpdatedAt,
    Status,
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
    pub q: Option<String>,
    pub status: Option<RoleStatus>,
    pub sort: Vec<SortKey<RoleSort>>,
}

#[derive(Debug, Clone)]
pub struct NewRole {
    pub name: String,
    pub description: String,
    pub permission_codes: Vec<String>,
    pub grantable_role_ids: Vec<Uuid>,
}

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
    System,
    InUse { users: u64 },
    Referenced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionInfo {
    pub code: String,
    pub description: String,
}

pub trait RoleAdminRepo: Send + Sync {
    fn list(
        &self,
        filter: &RoleFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<RoleRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<RoleRecord>, RepoError>> + Send;

    fn create(
        &self,
        role: NewRole,
        actor: &str,
    ) -> impl Future<Output = Result<RoleRecord, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: RolePatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<RoleRecord>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<RoleDeletion, RepoError>> + Send;

    fn list_permissions(
        &self,
    ) -> impl Future<Output = Result<Vec<PermissionInfo>, RepoError>> + Send;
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

    fn active_ids_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<uuid::Uuid>, RepoError>> + Send;

    fn list_active_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<Session>, RepoError>> + Send;

    fn revoke_for_user(
        &self,
        user_id: uuid::Uuid,
        session_id: uuid::Uuid,
        reason: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn revoke_all_for_user(
        &self,
        user_id: uuid::Uuid,
        except: Option<uuid::Uuid>,
        reason: &str,
    ) -> impl Future<Output = Result<Vec<uuid::Uuid>, RepoError>> + Send;
}

pub mod revoke_reason {
    pub const LOGOUT: &str = "LOGOUT";
    pub const FORCED: &str = "FORCED";
    pub const USER: &str = "USER";
}

pub trait RoleRepo: Send + Sync {
    fn find_permission_codes_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<String>, RepoError>> + Send;

    fn is_super_admin(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn find_grantable_role_ids(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<uuid::Uuid>, RepoError>> + Send;

    fn find_role_ids_for_user(
        &self,
        user_id: uuid::Uuid,
    ) -> impl Future<Output = Result<Vec<uuid::Uuid>, RepoError>> + Send;

    fn list_active_roles(
        &self,
        only: Option<&[uuid::Uuid]>,
    ) -> impl Future<Output = Result<Vec<RoleOption>, RepoError>> + Send;

    fn find_assignable(
        &self,
        ids: &[uuid::Uuid],
    ) -> impl Future<Output = Result<Vec<AssignableRole>, RepoError>> + Send;
}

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

pub trait PasswordTokenRepo: Send + Sync {
    fn issue(
        &self,
        kind: PasswordTokenKind,
        user_id: uuid::Uuid,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn find_user_by_token(
        &self,
        kind: PasswordTokenKind,
        token_hash: &str,
    ) -> impl Future<Output = Result<Option<User>, RepoError>> + Send;

    fn activate_with_init_token(
        &self,
        token_hash: &str,
        password_hash: &str,
        username: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn reset_password_with_token(
        &self,
        token_hash: &str,
        user_id: uuid::Uuid,
        password_hash: &str,
        outbox: OutboxMessage,
    ) -> impl Future<Output = Result<Option<Vec<uuid::Uuid>>, RepoError>> + Send;
}
