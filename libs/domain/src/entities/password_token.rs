use crate::entities::user::UserStatus;

/// Loại token đặt mật khẩu (cột `password_tokens.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordTokenKind {
    /// Kích hoạt tài khoản do admin tạo: đặt mật khẩu lần đầu.
    Init,
    /// Quên mật khẩu: đặt lại mật khẩu cho tài khoản đang hoạt động.
    ResetPassword,
}

impl PasswordTokenKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PasswordTokenKind::Init => "INIT",
            PasswordTokenKind::ResetPassword => "RESET_PASSWORD",
        }
    }

    /// Trạng thái user mà loại token này được cấp / được dùng.
    pub fn required_user_status(self) -> UserStatus {
        match self {
            PasswordTokenKind::Init => UserStatus::PendingPassword,
            PasswordTokenKind::ResetPassword => UserStatus::Active,
        }
    }
}
