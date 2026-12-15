use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::entities::item::ItemRef;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorRecord {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    pub tax_code: Option<String>,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub notes: Option<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorItemRecord {
    pub vendor_id: Uuid,
    pub item: ItemRef,
    pub vendor_item_code: Option<String>,
    pub vendor_item_name: Option<String>,
    pub created_at: DateTime<Utc>,
}
