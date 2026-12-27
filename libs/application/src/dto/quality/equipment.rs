use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::quality::equipment::{Equipment, EquipmentKind, EquipmentLog, EquipmentLogKind},
    pagination::PageRequest,
    repositories::quality::equipment::EquipmentFilter,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::SignatureResponse;
use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::{normalize_search, page_request, serialize_opt_dt_to_3millis},
    purchasing::UserRefResponse,
};

#[derive(Debug, Deserialize, Validate)]
pub struct EquipmentListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub kind: Option<EquipmentKind>,
    pub is_active: Option<bool>,
    pub attention: Option<bool>,
}

impl EquipmentListQuery {
    pub fn into_filter(self) -> (EquipmentFilter, PageRequest) {
        (
            EquipmentFilter {
                q: normalize_search(self.q),
                kind: self.kind,
                is_active: self.is_active,
                attention: self.attention == Some(true),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct EquipmentLogListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub kind: Option<EquipmentLogKind>,
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct EquipmentRequest {
    #[validate(length(min = 1, max = 50, message = "Mã thiết bị từ 1 đến 50 ký tự"))]
    pub code: String,
    #[validate(length(min = 1, max = 255, message = "Tên thiết bị từ 1 đến 255 ký tự"))]
    pub name: String,
    pub kind: EquipmentKind,
    #[validate(length(max = 255, message = "Nơi đặt tối đa 255 ký tự"))]
    pub location: Option<String>,
    #[validate(length(max = 255, message = "Hãng, model tối đa 255 ký tự"))]
    pub model: Option<String>,
    #[validate(length(max = 100, message = "Số máy tối đa 100 ký tự"))]
    pub serial_no: Option<String>,
    #[validate(length(max = 500, message = "Giới hạn cho phép tối đa 500 ký tự"))]
    pub limits: Option<String>,
    #[validate(range(min = 1, max = 3650, message = "Chu kỳ hiệu chuẩn từ 1 đến 3650 ngày"))]
    pub calibration_days: Option<i32>,
    #[validate(range(min = 1, max = 3650, message = "Chu kỳ bảo trì từ 1 đến 3650 ngày"))]
    pub maintenance_days: Option<i32>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct EquipmentLogRequest {
    pub kind: EquipmentLogKind,
    pub performed_at: DateTime<Utc>,
    #[validate(length(min = 1, max = 2000, message = "Nội dung đã làm từ 1 đến 2000 ký tự"))]
    pub details: String,
    #[validate(length(max = 255, message = "Số đo tối đa 255 ký tự"))]
    pub reading: Option<String>,
    pub passed: bool,
    pub next_due_on: Option<NaiveDate>,
}

#[derive(Debug, Serialize)]
pub struct EquipmentResponse {
    pub id: Uuid,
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
    pub revision: i32,
    pub calibration_due_on: Option<NaiveDate>,
    pub maintenance_due_on: Option<NaiveDate>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub last_cleaned_at: Option<DateTime<Utc>>,
    pub overdue: bool,
    pub faulty: bool,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<Equipment> for EquipmentResponse {
    fn from(e: Equipment) -> Self {
        let c = e.content;
        Self {
            id: e.id,
            code: c.code,
            name: c.name,
            kind: c.kind,
            location: c.location,
            model: c.model,
            serial_no: c.serial_no,
            limits: c.limits,
            calibration_days: c.calibration_days,
            maintenance_days: c.maintenance_days,
            notes: c.notes,
            is_active: c.is_active,
            revision: e.revision,
            calibration_due_on: e.calibration_due_on,
            maintenance_due_on: e.maintenance_due_on,
            last_cleaned_at: e.last_cleaned_at,
            overdue: e.overdue,
            faulty: e.faulty,
            created_by: e.created_by.into(),
            created_at: e.created_at,
            updated_at: e.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct EquipmentLogResponse {
    pub id: Uuid,
    pub kind: EquipmentLogKind,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub performed_at: DateTime<Utc>,
    pub details: String,
    pub reading: Option<String>,
    pub passed: bool,
    pub next_due_on: Option<NaiveDate>,
    pub created: SignatureResponse,
    pub checked: Option<SignatureResponse>,
}

impl From<EquipmentLog> for EquipmentLogResponse {
    fn from(l: EquipmentLog) -> Self {
        Self {
            id: l.id,
            kind: l.kind,
            performed_at: l.performed_at,
            details: l.details,
            reading: l.reading,
            passed: l.passed,
            next_due_on: l.next_due_on,
            created: l.created.into(),
            checked: l.checked.map(Into::into),
        }
    }
}
