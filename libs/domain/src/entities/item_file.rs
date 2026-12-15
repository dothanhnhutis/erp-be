use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{purchase_order::UserRef, vendor::VendorRef},
    errors::DomainError,
};

pub const ITEM_IMAGE_MAIN_FILE: &str = "main.jpg";
pub const ITEM_IMAGE_THUMB_FILE: &str = "thumb.jpg";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DocType {
    Msds,
    Tds,
    Composition,
    Specification,
    Certificate,
    Other,
}

impl DocType {
    pub const ALL: [DocType; 6] = [
        DocType::Msds,
        DocType::Tds,
        DocType::Composition,
        DocType::Specification,
        DocType::Certificate,
        DocType::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DocType::Msds => "MSDS",
            DocType::Tds => "TDS",
            DocType::Composition => "COMPOSITION",
            DocType::Specification => "SPECIFICATION",
            DocType::Certificate => "CERTIFICATE",
            DocType::Other => "OTHER",
        }
    }

    pub fn is_versioned(self) -> bool {
        !matches!(self, DocType::Certificate | DocType::Other)
    }
}

impl std::str::FromStr for DocType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        DocType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidDocType(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemImageRef {
    pub file_id: Uuid,
    pub destination: String,
}

impl ItemImageRef {
    pub fn main_key(&self) -> String {
        format!("{}/{ITEM_IMAGE_MAIN_FILE}", self.destination)
    }

    pub fn thumb_key(&self) -> String {
        format!("{}/{ITEM_IMAGE_THUMB_FILE}", self.destination)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemImageRecord {
    pub image: ItemImageRef,
    pub item_id: Uuid,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    pub size: i64,
    pub original_name: String,
    pub uploaded_by: UserRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDocumentRecord {
    pub file_id: Uuid,
    pub item_id: Uuid,
    pub doc_type: DocType,
    pub vendor: Option<VendorRef>,
    pub title: String,
    pub version: Option<String>,
    pub issued_on: Option<NaiveDate>,
    pub expires_on: Option<NaiveDate>,
    pub notes: Option<String>,
    pub key: String,
    pub original_name: String,
    pub mime_type: String,
    pub size: i64,
    pub uploaded_by: UserRef,
    pub is_current: bool,
    pub is_expired: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn doc_type_roundtrips_and_rejects_unknown() {
        for t in DocType::ALL {
            assert_eq!(DocType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        assert!(DocType::from_str("COA").is_err());
        assert!(DocType::Msds.is_versioned() && !DocType::Certificate.is_versioned());
    }
}
