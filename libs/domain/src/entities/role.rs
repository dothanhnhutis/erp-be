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

#[derive(Debug, Clone)]
pub struct RoleRecord {
    pub id: Uuid,
    pub code: Option<String>,
    pub name: String,
    pub description: String,
    pub status: RoleStatus,
    pub permission_codes: Vec<String>,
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
