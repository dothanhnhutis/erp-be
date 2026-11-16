//! Tài khoản của tôi: user tự sửa thông tin, đổi mật khẩu.

use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::dto::{avatar::AvatarResponse, user::UserResponse};

/// `GET /users/me`, `PATCH /users/me`: thông tin tài khoản + ảnh đại diện.
#[derive(Debug, Serialize)]
pub struct MeResponse {
    #[serde(flatten)]
    pub user: UserResponse,
    pub avatar: Option<AvatarResponse>,
}

/// `PATCH /users/me`. Trường bỏ trống = giữ nguyên.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateMeRequest {
    #[validate(length(max = 100, message = "Tên hiển thị tối đa 100 ký tự"))]
    pub username: Option<String>,
}

/// `PUT /users/me/password`
#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ChangePasswordRequest {
    #[validate(length(min = 1, max = 128, message = "Vui lòng nhập mật khẩu hiện tại"))]
    pub current_password: String,
    #[validate(length(min = 8, max = 128, message = "Mật khẩu phải dài từ 8 đến 128 ký tự"))]
    pub new_password: String,
}

// Không derive Debug: tránh lộ mật khẩu khi log.
impl std::fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .field("current_password", &"***")
            .field("new_password", &"***")
            .finish()
    }
}

#[derive(Debug, Serialize)]
pub struct ChangePasswordResponse {
    pub message: &'static str,
    /// Số thiết bị khác vừa bị đăng xuất.
    pub revoked_sessions: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_password_request_bounds_and_redacted_debug() {
        let req = |current: &str, new: &str| ChangePasswordRequest {
            current_password: current.into(),
            new_password: new.into(),
        };
        assert!(req("old", "Password@1").validate().is_ok());
        assert!(req("", "Password@1").validate().is_err());
        assert!(req("old", "short").validate().is_err());
        assert!(req("old", &"x".repeat(129)).validate().is_err());

        let dbg = format!("{:?}", req("BiMat@123", "MoiHon@456"));
        assert!(!dbg.contains("BiMat") && !dbg.contains("MoiHon"), "{dbg}");
    }

    #[test]
    fn update_me_rejects_unknown_fields() {
        assert!(serde_json::from_value::<UpdateMeRequest>(serde_json::json!({ "email": "x@y.z" })).is_err());
        let req: UpdateMeRequest = serde_json::from_value(serde_json::json!({ "username": "An" })).unwrap();
        assert_eq!(req.username.as_deref(), Some("An"));
    }
}
