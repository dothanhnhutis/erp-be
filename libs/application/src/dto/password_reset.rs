use serde::{Deserialize, Serialize};
use validator::Validate;

pub const INVALID_RESET_LINK: &str = "Liên kết đặt lại mật khẩu không hợp lệ hoặc đã hết hạn";

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ForgotPasswordRequest {
    #[validate(
        email(message = "Email không hợp lệ"),
        length(max = 255, message = "Email không hợp lệ")
    )]
    pub email: String,
}

#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PasswordResetInfoRequest {
    #[validate(length(
        min = 1,
        max = 128,
        message = "Liên kết đặt lại mật khẩu không hợp lệ hoặc đã hết hạn"
    ))]
    pub token: String,
}

impl std::fmt::Debug for PasswordResetInfoRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasswordResetInfoRequest")
            .field("token", &"***")
            .finish()
    }
}

#[derive(Debug, Serialize)]
pub struct PasswordResetInfoResponse {
    pub email: String,
}

#[derive(Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ResetPasswordRequest {
    #[validate(length(
        min = 1,
        max = 128,
        message = "Liên kết đặt lại mật khẩu không hợp lệ hoặc đã hết hạn"
    ))]
    pub token: String,
    #[validate(length(min = 8, max = 128, message = "Mật khẩu phải dài từ 8 đến 128 ký tự"))]
    pub password: String,
}

impl std::fmt::Debug for ResetPasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetPasswordRequest")
            .field("token", &"***")
            .field("password", &"***")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgot_rejects_malformed_email() {
        assert!(
            ForgotPasswordRequest {
                email: "khong-phai-email".into()
            }
            .validate()
            .is_err()
        );
        assert!(
            ForgotPasswordRequest {
                email: "a@erp.vn".into()
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn reset_debug_hides_secrets() {
        let req = ResetPasswordRequest {
            token: "secret-token".into(),
            password: "Password@123".into(),
        };
        let shown = format!("{req:?}");
        assert!(!shown.contains("secret-token") && !shown.contains("Password@123"));
    }
}
