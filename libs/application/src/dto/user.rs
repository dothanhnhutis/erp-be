use chrono::{DateTime, Utc};
use domain::{
    entities::user::{User, UserStatus},
    pagination::{PageRequest, SortOrder},
    repositories::{UserFilter, UserSort, UserWithRoles},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::{normalize_search, page_request, serialize_opt_dt_to_3millis},
};

/// Khớp cột `users.username VARCHAR(100)` (tính theo ký tự).
pub const DISPLAY_NAME_MAX_CHARS: usize = 100;

/// Chuẩn hoá tên hiển thị: trim; chuỗi rỗng (kể cả toàn dấu cách) coi như không nhập.
pub fn normalize_display_name(name: Option<String>) -> Option<String> {
    name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty())
}

/// Admin tạo user mới: email + danh sách role (+ tên hiển thị nếu đã biết).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateUserRequest {
    #[validate(
        email(message = "Email không hợp lệ"),
        length(max = 255, message = "Email không hợp lệ")
    )]
    pub email: String,
    /// Tên hiển thị (tuỳ chọn). User xác nhận/sửa khi kích hoạt.
    #[validate(length(max = 100, message = "Tên hiển thị tối đa 100 ký tự"))]
    pub username: Option<String>,
    pub role_ids: Vec<uuid::Uuid>,
}

/// User trả về cho client — KHÔNG có `password_hash`.
#[derive(Debug, Serialize)]
pub struct UserResponse {
    pub id: uuid::Uuid,
    pub email: String,
    pub username: Option<String>,
    pub status: UserStatus,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<User> for UserResponse {
    fn from(u: User) -> Self {
        Self {
            id: u.id,
            email: u.email,
            username: u.username,
            status: u.status,
            created_at: u.created_at,
            updated_at: u.updated_at,
        }
    }
}

// ==========================================================
// Quản trị người dùng
// ==========================================================

/// `GET /users?page=&page_size=&q=&status=&role_id=&sort=&order=`
#[derive(Debug, Deserialize, Validate)]
pub struct UserListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong email hoặc tên hiển thị.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<UserStatus>,
    pub role_id: Option<Uuid>,
    /// `created_at` (mặc định, mới nhất trước) | `email` | `username`.
    pub sort: Option<UserSort>,
    pub order: Option<SortOrder>,
}

impl UserListQuery {
    pub fn into_filter(self) -> (UserFilter, PageRequest) {
        let sort = self.sort.unwrap_or(UserSort::CreatedAt);
        let default_order = match sort {
            UserSort::CreatedAt => SortOrder::Desc,
            UserSort::Email | UserSort::Username => SortOrder::Asc,
        };
        (
            UserFilter {
                q: normalize_search(self.q),
                status: self.status,
                role_id: self.role_id,
                sort,
                order: self.order.unwrap_or(default_order),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RoleRefResponse {
    pub id: Uuid,
    pub name: String,
    /// Có giá trị = vai trò hệ thống.
    pub code: Option<String>,
}

/// User kèm vai trò — dùng cho danh sách, chi tiết và kết quả sửa. KHÔNG có `password_hash`.
#[derive(Debug, Clone, Serialize)]
pub struct UserDetailResponse {
    pub id: Uuid,
    pub email: String,
    pub username: Option<String>,
    pub status: UserStatus,
    pub roles: Vec<RoleRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub deactivated_at: Option<DateTime<Utc>>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<UserWithRoles> for UserDetailResponse {
    fn from(u: UserWithRoles) -> Self {
        Self {
            id: u.user.id,
            email: u.user.email,
            username: u.user.username,
            status: u.user.status,
            roles: u
                .roles
                .into_iter()
                .map(|r| RoleRefResponse {
                    id: r.id,
                    name: r.name,
                    code: r.code,
                })
                .collect(),
            deactivated_at: u.user.deactivated_at,
            created_at: u.user.created_at,
            updated_at: u.user.updated_at,
        }
    }
}

/// `PATCH /users/{id}`. Trường bỏ trống = giữ nguyên; `role_ids` thay toàn bộ vai trò.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateUserRequest {
    #[validate(length(max = 100, message = "Tên hiển thị tối đa 100 ký tự"))]
    pub username: Option<String>,
    pub role_ids: Option<Vec<Uuid>>,
}

/// Trạng thái admin được đặt (không thể đặt về "chờ kích hoạt").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum TargetUserStatus {
    #[serde(rename = "ACTIVE")]
    Active,
    #[serde(rename = "DEACTIVATED")]
    Deactivated,
}

impl From<TargetUserStatus> for UserStatus {
    fn from(s: TargetUserStatus) -> Self {
        match s {
            TargetUserStatus::Active => UserStatus::Active,
            TargetUserStatus::Deactivated => UserStatus::Deactivated,
        }
    }
}

/// `PUT /users/{id}/status`
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateUserStatusRequest {
    pub status: TargetUserStatus,
}

/// User mở link trong email: token + mật khẩu mới (+ tên hiển thị).
#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ActivateAccountRequest {
    #[validate(length(
        min = 1,
        max = 128,
        message = "Liên kết kích hoạt không hợp lệ hoặc đã hết hạn"
    ))]
    pub token: String,
    #[validate(length(min = 8, max = 128, message = "Mật khẩu phải dài từ 8 đến 128 ký tự"))]
    pub password: String,
    /// Tên hiển thị. Bỏ trống → giữ tên admin đã nhập; nếu admin cũng chưa nhập thì bắt buộc.
    #[validate(length(max = 100, message = "Tên hiển thị tối đa 100 ký tự"))]
    pub username: Option<String>,
}

// Không derive Debug: tránh lộ token/mật khẩu khi log.
impl std::fmt::Debug for ActivateAccountRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivateAccountRequest")
            .field("token", &"***")
            .field("password", &"***")
            .field("username", &self.username)
            .finish()
    }
}

/// Trang kích hoạt hỏi trước: link còn hợp lệ không, và điền sẵn email/tên.
#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ActivationInfoRequest {
    #[validate(length(
        min = 1,
        max = 128,
        message = "Liên kết kích hoạt không hợp lệ hoặc đã hết hạn"
    ))]
    pub token: String,
}

impl std::fmt::Debug for ActivationInfoRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivationInfoRequest")
            .field("token", &"***")
            .finish()
    }
}

#[derive(Debug, Serialize)]
pub struct ActivationInfoResponse {
    pub email: String,
    /// Tên admin đã nhập (nếu có) để điền sẵn.
    pub username: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_is_trimmed_and_blank_means_none() {
        assert_eq!(
            normalize_display_name(Some("  Nguyễn Văn A ".into())),
            Some("Nguyễn Văn A".into())
        );
        assert_eq!(normalize_display_name(Some("   ".into())), None);
        assert_eq!(normalize_display_name(None), None);
    }

    #[test]
    fn display_name_limit_counts_characters_not_bytes() {
        // 100 ký tự có dấu (> 100 byte) vẫn hợp lệ; 101 ký tự bị chặn trước khi tới DB.
        let ok = CreateUserRequest {
            email: "a@erp.vn".into(),
            username: Some("ễ".repeat(DISPLAY_NAME_MAX_CHARS)),
            role_ids: vec![],
        };
        assert!(ok.validate().is_ok());

        let too_long = ActivateAccountRequest {
            token: "t".into(),
            password: "Password@123".into(),
            username: Some("a".repeat(DISPLAY_NAME_MAX_CHARS + 1)),
        };
        assert!(too_long.validate().is_err());
    }
}
