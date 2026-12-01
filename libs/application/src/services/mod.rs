pub mod account_service;
pub mod activation_service;
pub mod auth_service;
pub mod avatar_service;
pub mod catalog;
pub mod guards;
pub mod master_data;
pub mod notification;
pub mod password_reset_service;
pub mod production;
pub mod purchasing;
pub mod role_service;
pub mod scheduled_job;
pub mod session_service;
pub mod stock;
pub mod user_service;
pub mod warehouse;

use chrono::{DateTime, Utc};
use domain::entities::user::User;

/// Token đặt mật khẩu (kích hoạt / đặt lại) vừa sinh cho worker gửi mail.
/// `raw_token` chỉ tồn tại trong bộ nhớ để dựng link; DB chỉ lưu hash.
pub struct IssuedPasswordToken {
    pub user: User,
    pub raw_token: String,
    pub expires_at: DateTime<Utc>,
}
