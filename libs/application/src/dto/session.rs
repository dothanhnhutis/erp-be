//! Phiên đăng nhập (thiết bị) của user.

use chrono::{DateTime, Utc};
use domain::entities::session::{DeviceType, Session};
use serde::Serialize;
use uuid::Uuid;

use crate::dto::auth::serialize_dt_to_3millis;

/// Một thiết bị đang đăng nhập. KHÔNG có hash refresh token.
#[derive(Debug, Serialize)]
pub struct SessionResponse {
    pub id: Uuid,
    pub device_name: Option<String>,
    pub device_type: DeviceType,
    pub app_version: Option<String>,
    /// IP lúc đăng nhập.
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    /// Lúc đăng nhập.
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    /// Lần cuối dùng (ghi DB có throttle → gần đúng, sai lệch tối đa vài phút).
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub last_seen_at: DateTime<Utc>,
    /// Hết hạn nếu không dùng tiếp (hạn trượt, không vượt hạn tuyệt đối).
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub expires_at: DateTime<Utc>,
    /// Thiết bị đang gửi request này.
    pub current: bool,
}

impl SessionResponse {
    pub fn new(s: Session, current_session: Option<Uuid>) -> Self {
        Self {
            current: current_session == Some(s.id),
            id: s.id,
            device_name: s.device_name,
            device_type: s.device_type,
            app_version: s.app_version,
            ip_address: s.ip_address,
            user_agent: s.user_agent,
            created_at: s.created_at,
            last_seen_at: s.last_seen_at,
            expires_at: s.expires_at.min(s.absolute_expires_at),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RevokedSessionsResponse {
    /// Số phiên vừa bị thu hồi.
    pub revoked: usize,
}
