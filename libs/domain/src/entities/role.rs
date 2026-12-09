use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{errors::DomainError, repositories::RoleRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RoleStatus {
    #[serde(rename = "ACTIVE")]
    Active,
    #[serde(rename = "DEACTIVATED")]
    Deactivated,
}

impl RoleStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RoleStatus::Active => "ACTIVE",
            RoleStatus::Deactivated => "DEACTIVATED",
        }
    }
}

impl std::str::FromStr for RoleStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ACTIVE" => Ok(RoleStatus::Active),
            "DEACTIVATED" => Ok(RoleStatus::Deactivated),
            other => Err(DomainError::InvalidRoleStatus(other.to_owned())),
        }
    }
}

/// Vai trò kèm tập quyền và số user (chưa xoá) đang được gán — read model cho màn quản trị.
#[derive(Debug, Clone)]
pub struct RoleRecord {
    pub id: Uuid,
    /// Có giá trị = vai trò hệ thống (vd `SUPER_ADMIN`): chỉ được đổi tên và mô tả.
    pub code: Option<String>,
    pub name: String,
    pub description: String,
    pub status: RoleStatus,
    /// Sắp theo mã.
    pub permission_codes: Vec<String>,
    /// Vai trò mà người giữ vai trò này được gán cho người khác (cạnh trực tiếp), theo tên.
    pub grantable_roles: Vec<RoleRef>,
    pub user_count: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl RoleRecord {
    pub fn is_system(&self) -> bool {
        self.code.is_some()
    }
}
