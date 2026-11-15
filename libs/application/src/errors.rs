use domain::{
    errors::DomainError,
    repositories::{
        CHK_ROLES_SYSTEM_PROTECTED, FK_ROLE_PERMISSIONS_PERMISSION, FK_USER_ROLES_ROLE, RepoError,
    },
};
use thiserror::Error;

/// Gán role không tồn tại / đã vô hiệu hoá / đã xoá.
pub const ROLE_NOT_ASSIGNABLE: &str = "Vai trò không tồn tại hoặc đã bị vô hiệu hoá";

/// Đổi quyền / trạng thái / xoá vai trò hệ thống (vd Super Admin).
pub const SYSTEM_ROLE_PROTECTED: &str =
    "Vai trò hệ thống chỉ được đổi tên và mô tả; không thể đổi quyền, vô hiệu hoá hoặc xoá";

pub const PERMISSION_NOT_FOUND: &str = "Quyền không tồn tại";

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Unauthorized: {0}")]
    Unauthorized(String),

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Conflict error: {0}")]
    Conflict(String),

    /// Gọi quá dày; client nên đợi `retry_after_secs` giây (HTTP 429 + `Retry-After`).
    #[error("Too many requests: {message}")]
    TooManyRequests {
        message: String,
        retry_after_secs: u64,
    },

    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<DomainError> for AppError {
    fn from(e: DomainError) -> Self {
        match e {
            DomainError::InvalidEmail(m)
            | DomainError::InvalidUserStatus(m)
            | DomainError::InvalidDeviceType(m)
            | DomainError::InvalidRoleStatus(m)
            | DomainError::InvalidPasswordTokenType(m)
            | DomainError::RevokedPasswordToken(m) => AppError::Validation(m),
            DomainError::Conflict(m) => AppError::Conflict(m),
        }
    }
}

impl From<RepoError> for AppError {
    fn from(e: RepoError) -> Self {
        match e {
            RepoError::NotFound => AppError::NotFound("Không tìm thấy".into()),
            RepoError::UniqueViolation(c) => {
                let msg = match c.as_str() {
                    "idx_users_email_unique" => "Email đã được sử dụng",
                    "uq_roles_name" => "Tên vai trò đã tồn tại",
                    _ => "Dữ liệu đã tồn tại",
                };
                AppError::Conflict(msg.into())
            }
            RepoError::ForeignKeyViolation(c) => {
                let msg = match c.as_str() {
                    FK_USER_ROLES_ROLE => ROLE_NOT_ASSIGNABLE,
                    FK_ROLE_PERMISSIONS_PERMISSION => PERMISSION_NOT_FOUND,
                    _ => "Tham chiếu không hợp lệ",
                };
                AppError::Validation(msg.into())
            }
            // Trigger bảo vệ vai trò hệ thống là lớp chặn cuối; ràng buộc khác vi phạm = lỗi code.
            RepoError::CheckViolation(c) if c == CHK_ROLES_SYSTEM_PROTECTED => {
                AppError::Conflict(SYSTEM_ROLE_PROTECTED.into())
            }
            RepoError::CheckViolation(c) => AppError::Internal(format!("vi phạm ràng buộc {c}")),
            // DB chứa dữ liệu domain coi là sai → lỗi hệ thống, KHÔNG phải lỗi client
            RepoError::Mapping(d) => AppError::Internal(d.to_string()),
            RepoError::Unexpected(err) => AppError::Internal(err.to_string()),
        }
    }
}

// impl From<StorageError> for AppError {
//     fn from(e: StorageError) -> Self {
//         match e {
//             StorageError::Unavailable(err) => AppError::Internal(err.to_string()),
//             StorageError::Unauthorized => AppError::Internal(String::new()),
//             StorageError::NotFound { key } => AppError::Internal(key.to_string()),
//             StorageError::InvalidRequest(err) => AppError::Internal(err.to_string()),
//             StorageError::Internal(err) => AppError::Internal(err.to_string()),
//         }
//     }
// }
