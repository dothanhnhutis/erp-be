use crate::entities::user::UserStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordTokenKind {
    Init,
    ResetPassword,
}

impl PasswordTokenKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PasswordTokenKind::Init => "INIT",
            PasswordTokenKind::ResetPassword => "RESET_PASSWORD",
        }
    }

    pub fn required_user_status(self) -> UserStatus {
        match self {
            PasswordTokenKind::Init => UserStatus::PendingPassword,
            PasswordTokenKind::ResetPassword => UserStatus::Active,
        }
    }
}
