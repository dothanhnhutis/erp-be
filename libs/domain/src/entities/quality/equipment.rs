use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use super::{Signature, code_enum};
use crate::entities::purchase_order::UserRef;

code_enum!(EquipmentKind {
    Machine => "MACHINE",
    Instrument => "INSTRUMENT",
    Room => "ROOM",
    Utility => "UTILITY",
    Other => "OTHER",
});

code_enum!(EquipmentLogKind {
    Cleaning => "CLEANING",
    Monitoring => "MONITORING",
    Calibration => "CALIBRATION",
    Maintenance => "MAINTENANCE",
    Repair => "REPAIR",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquipmentContent {
    pub code: String,
    pub name: String,
    pub kind: EquipmentKind,
    pub location: Option<String>,
    pub model: Option<String>,
    pub serial_no: Option<String>,
    pub limits: Option<String>,
    pub calibration_days: Option<i32>,
    pub maintenance_days: Option<i32>,
    pub notes: Option<String>,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Equipment {
    pub id: Uuid,
    pub content: EquipmentContent,
    pub revision: i32,
    pub calibration_due_on: Option<NaiveDate>,
    pub maintenance_due_on: Option<NaiveDate>,
    pub last_cleaned_at: Option<DateTime<Utc>>,
    pub overdue: bool,
    pub faulty: bool,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquipmentLog {
    pub id: Uuid,
    pub kind: EquipmentLogKind,
    pub performed_at: DateTime<Utc>,
    pub details: String,
    pub reading: Option<String>,
    pub passed: bool,
    pub next_due_on: Option<NaiveDate>,
    pub created: Signature,
    pub checked: Option<Signature>,
}
