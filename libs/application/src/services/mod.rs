pub mod account_service;
pub mod activation_service;
pub mod audit_log;
pub mod auth_service;
pub mod avatar_service;
pub mod catalog;
pub mod guards;
pub mod master_data;
pub mod notification;
pub mod operation_mode;
pub mod password_reset_service;
pub mod production;
pub mod purchasing;
pub mod quality;
pub mod role_service;
pub mod sales;
pub mod scheduled_job;
pub mod session_service;
pub mod stock;
pub mod user_service;
pub mod warehouse;

use chrono::{DateTime, Utc};
use domain::entities::user::User;

pub struct IssuedPasswordToken {
    pub user: User,
    pub raw_token: String,
    pub expires_at: DateTime<Utc>,
}
