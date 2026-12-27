use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{entities::purchase_order::UserRef, errors::DomainError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OperationMode {
    Basic,
    Gmp,
}

impl OperationMode {
    pub const ALL: [OperationMode; 2] = [OperationMode::Basic, OperationMode::Gmp];

    pub fn as_str(self) -> &'static str {
        match self {
            OperationMode::Basic => "BASIC",
            OperationMode::Gmp => "GMP",
        }
    }

    pub fn needs_quarantine(self, requires_qc: bool, matched: bool) -> bool {
        match self {
            OperationMode::Basic => !matched,
            OperationMode::Gmp => requires_qc || !matched,
        }
    }

    pub fn output_needs_quarantine(self, requires_qc: bool) -> bool {
        self.needs_quarantine(requires_qc, true)
    }

    pub fn release_needs_coa(self) -> bool {
        self == OperationMode::Gmp
    }

    pub fn allows_expired_use(self) -> bool {
        self == OperationMode::Basic
    }

    pub fn manual_release_basis(self) -> ReleaseBasis {
        match self {
            OperationMode::Basic => ReleaseBasis::Warehouse,
            OperationMode::Gmp => ReleaseBasis::Qc,
        }
    }
}

impl FromStr for OperationMode {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        OperationMode::ALL
            .into_iter()
            .find(|m| m.as_str() == s)
            .ok_or_else(|| DomainError::InvalidOperationMode(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReleaseBasis {
    Qc,
    Warehouse,
}

impl ReleaseBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            ReleaseBasis::Qc => "QC",
            ReleaseBasis::Warehouse => "WAREHOUSE",
        }
    }
}

impl FromStr for ReleaseBasis {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "QC" => Ok(ReleaseBasis::Qc),
            "WAREHOUSE" => Ok(ReleaseBasis::Warehouse),
            _ => Err(DomainError::InvalidOperationMode(s.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationModeChange {
    pub id: Uuid,
    pub mode: OperationMode,
    pub reason: String,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GmpReadiness {
    pub missing_coa: u64,
    pub expired_in_stock: u64,
    pub expired_in_use: u64,
    pub untested: u64,
    pub sale_blocked: u64,
    pub warehouse_accepted: u64,
    pub items_without_spec: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_round_trip() {
        for m in OperationMode::ALL {
            assert_eq!(OperationMode::from_str(m.as_str()).unwrap(), m);
            assert_eq!(serde_json::to_value(m).unwrap(), m.as_str());
        }
        assert!(OperationMode::from_str("ISO").is_err());
    }

    #[test]
    fn basic_mode_only_holds_mismatched_goods() {
        assert!(!OperationMode::Basic.needs_quarantine(true, true));
        assert!(OperationMode::Basic.needs_quarantine(false, false));
        assert!(OperationMode::Gmp.needs_quarantine(true, true));
        assert!(!OperationMode::Gmp.needs_quarantine(false, true));
        assert!(OperationMode::Gmp.needs_quarantine(false, false));
    }

    #[test]
    fn only_gmp_releases_count_as_qc() {
        assert_eq!(
            OperationMode::Basic.manual_release_basis(),
            ReleaseBasis::Warehouse
        );
        assert_eq!(OperationMode::Gmp.manual_release_basis(), ReleaseBasis::Qc);
    }
}
