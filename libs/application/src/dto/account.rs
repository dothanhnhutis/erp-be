//! Tài khoản của tôi: user tự sửa thông tin, đổi mật khẩu.

use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::dto::{
    avatar::AvatarResponse,
    user::{RoleRefResponse, UserResponse},
};

/// `GET /users/me`, `PATCH /users/me`: thông tin tài khoản + ảnh đại diện + quyền, để erp-web
/// ẩn / hiện chức năng (BE vẫn tự chặn 403).
#[derive(Debug, Serialize)]
pub struct MeResponse {
    #[serde(flatten)]
    pub user: UserResponse,
    pub avatar: Option<AvatarResponse>,
    /// Mã quyền đang có hiệu lực (gộp từ mọi role ACTIVE), sắp theo chữ cái.
    pub permissions: Vec<String>,
    /// Các role ACTIVE đang được gán, theo tên.
    pub roles: Vec<RoleRefResponse>,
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
    fn me_response_keeps_user_fields_flat_and_adds_roles_and_permissions() {
        use chrono::{TimeZone, Utc};
        use domain::entities::user::UserStatus;
        use uuid::Uuid;

        let at = Utc.with_ymd_and_hms(2026, 12, 3, 8, 0, 0).unwrap();
        let me = MeResponse {
            user: UserResponse {
                id: Uuid::nil(),
                email: "an@erp.vn".into(),
                username: Some("An".into()),
                status: UserStatus::Active,
                created_at: at,
                updated_at: at,
            },
            avatar: None,
            permissions: vec!["STOCK_VIEW".into(), "VENDOR_INVOICE_POST".into()],
            roles: vec![
                RoleRefResponse {
                    id: Uuid::nil(),
                    name: "Kế toán".into(),
                    code: None,
                },
                RoleRefResponse {
                    id: Uuid::max(),
                    name: "Super Admin".into(),
                    code: Some("SUPER_ADMIN".into()),
                },
            ],
        };
        let v = serde_json::to_value(&me).unwrap();
        assert_eq!(v["email"], "an@erp.vn");
        assert_eq!(v["status"], "ACTIVE");
        assert!(v["avatar"].is_null());
        assert_eq!(
            v["permissions"],
            serde_json::json!(["STOCK_VIEW", "VENDOR_INVOICE_POST"])
        );
        assert_eq!(
            v["roles"],
            serde_json::json!([
                {"id": Uuid::nil(), "name": "Kế toán", "code": null},
                {"id": Uuid::max(), "name": "Super Admin", "code": "SUPER_ADMIN"}
            ])
        );
        assert!(v.get("user").is_none());
    }

    #[test]
    fn update_me_rejects_unknown_fields() {
        assert!(
            serde_json::from_value::<UpdateMeRequest>(serde_json::json!({ "email": "x@y.z" }))
                .is_err()
        );
        let req: UpdateMeRequest =
            serde_json::from_value(serde_json::json!({ "username": "An" })).unwrap();
        assert_eq!(req.username.as_deref(), Some("An"));
    }
}
