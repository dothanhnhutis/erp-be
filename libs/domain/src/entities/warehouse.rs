use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::DomainError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ZoneType {
    RawMaterial,
    Packaging,
    FinishedGood,
    SemiFinished,
    Solvent,
}

impl ZoneType {
    pub fn as_str(self) -> &'static str {
        match self {
            ZoneType::RawMaterial => "RAW_MATERIAL",
            ZoneType::Packaging => "PACKAGING",
            ZoneType::FinishedGood => "FINISHED_GOOD",
            ZoneType::SemiFinished => "SEMI_FINISHED",
            ZoneType::Solvent => "SOLVENT",
        }
    }
}

impl std::str::FromStr for ZoneType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "RAW_MATERIAL" => Ok(ZoneType::RawMaterial),
            "PACKAGING" => Ok(ZoneType::Packaging),
            "FINISHED_GOOD" => Ok(ZoneType::FinishedGood),
            "SEMI_FINISHED" => Ok(ZoneType::SemiFinished),
            "SOLVENT" => Ok(ZoneType::Solvent),
            other => Err(DomainError::InvalidZoneType(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BinType {
    Temporary,
    Preservation,
    Disposal,
    Returns,
}

impl BinType {
    pub fn as_str(self) -> &'static str {
        match self {
            BinType::Temporary => "TEMPORARY",
            BinType::Preservation => "PRESERVATION",
            BinType::Disposal => "DISPOSAL",
            BinType::Returns => "RETURNS",
        }
    }
}

impl std::str::FromStr for BinType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "TEMPORARY" => Ok(BinType::Temporary),
            "PRESERVATION" => Ok(BinType::Preservation),
            "DISPOSAL" => Ok(BinType::Disposal),
            "RETURNS" => Ok(BinType::Returns),
            other => Err(DomainError::InvalidBinType(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationRecord {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    pub is_active: bool,
    pub is_usable: bool,
    pub zone_count: u64,
    pub bin_count: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneRecord {
    pub id: Uuid,
    pub location: ParentRef,
    pub code: String,
    pub name: String,
    pub zone_type: ZoneType,
    pub is_active: bool,
    pub is_usable: bool,
    pub bin_count: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinRecord {
    pub id: Uuid,
    pub location: ParentRef,
    pub zone: ParentRef,
    pub code: String,
    pub name: String,
    pub bin_type: BinType,
    pub is_active: bool,
    pub is_usable: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn types_round_trip_through_str_and_serde() {
        for t in [
            ZoneType::RawMaterial,
            ZoneType::Packaging,
            ZoneType::FinishedGood,
            ZoneType::SemiFinished,
            ZoneType::Solvent,
        ] {
            assert_eq!(ZoneType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for t in [
            BinType::Temporary,
            BinType::Preservation,
            BinType::Disposal,
            BinType::Returns,
        ] {
            assert_eq!(BinType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        assert!(ZoneType::from_str("raw_material").is_err());
        assert!(ZoneType::from_str("FINISHED_GOODS").is_err());
        assert!(BinType::from_str("KHAC").is_err());
    }
}
