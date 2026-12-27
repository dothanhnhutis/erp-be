use chrono::{DateTime, Utc};
use domain::{
    entities::quality::spec::{Criterion, CriterionKind, SpecDetail, SpecRecord, SpecStatus},
    pagination::PageRequest,
    repositories::quality::spec::SpecFilter,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::SignatureResponse;
use crate::dto::{
    auth::serialize_dt_to_3millis,
    document_event::DocumentEventResponse,
    pagination::{normalize_search, page_request},
    purchasing::{ItemRefResponse, UserRefResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct SpecListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub status: Option<SpecStatus>,
    pub submitted: Option<bool>,
}

impl SpecListQuery {
    pub fn into_filter(self) -> (SpecFilter, PageRequest) {
        (
            SpecFilter {
                q: normalize_search(self.q),
                item_id: self.item_id,
                status: self.status,
                submitted: self.submitted,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CriterionRequest {
    #[validate(length(max = 255, message = "Tên chỉ tiêu tối đa 255 ký tự"))]
    pub name: String,
    #[validate(length(max = 255, message = "Phương pháp thử tối đa 255 ký tự"))]
    pub method: Option<String>,
    pub kind: CriterionKind,
    pub min_value: Option<Decimal>,
    pub max_value: Option<Decimal>,
    #[validate(length(max = 50, message = "Đơn vị tối đa 50 ký tự"))]
    pub unit: Option<String>,
    #[validate(length(max = 500, message = "Yêu cầu tối đa 500 ký tự"))]
    pub expected: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateSpecRequest {
    pub item_id: Uuid,
    #[validate(length(max = 1000, message = "Cách lấy mẫu tối đa 1000 ký tự"))]
    pub sampling: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[validate(nested)]
    pub criteria: Vec<CriterionRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateSpecRequest {
    pub revision: i32,
    #[validate(length(max = 1000, message = "Cách lấy mẫu tối đa 1000 ký tự"))]
    pub sampling: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[validate(nested)]
    pub criteria: Vec<CriterionRequest>,
}

#[derive(Debug, Serialize)]
pub struct CriterionResponse {
    pub name: String,
    pub method: Option<String>,
    pub kind: CriterionKind,
    pub min_value: Option<Decimal>,
    pub max_value: Option<Decimal>,
    pub unit: Option<String>,
    pub expected: Option<String>,
}

impl From<Criterion> for CriterionResponse {
    fn from(c: Criterion) -> Self {
        Self {
            name: c.name,
            method: c.method,
            kind: c.kind,
            min_value: c.min_value.map(|v| v.normalize()),
            max_value: c.max_value.map(|v| v.normalize()),
            unit: c.unit,
            expected: c.expected,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SpecResponse {
    pub id: Uuid,
    pub item: ItemRefResponse,
    pub version: i32,
    pub revision: i32,
    pub status: SpecStatus,
    pub criteria_count: u64,
    pub sampling: Option<String>,
    pub notes: Option<String>,
    pub review_notes: Option<String>,
    pub created_by: UserRefResponse,
    pub submitted: Option<SignatureResponse>,
    pub approved: Option<SignatureResponse>,
    pub obsoleted: Option<SignatureResponse>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<SpecRecord> for SpecResponse {
    fn from(s: SpecRecord) -> Self {
        Self {
            id: s.id,
            item: s.item.into(),
            version: s.version,
            revision: s.revision,
            status: s.status,
            criteria_count: s.criteria_count,
            sampling: s.sampling,
            notes: s.notes,
            review_notes: s.review_notes,
            created_by: s.created_by.into(),
            submitted: s.submitted.map(Into::into),
            approved: s.approved.map(Into::into),
            obsoleted: s.obsoleted.map(Into::into),
            created_at: s.created_at,
            updated_at: s.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SpecDetailResponse {
    #[serde(flatten)]
    pub spec: SpecResponse,
    pub criteria: Vec<CriterionResponse>,
    pub events: Vec<DocumentEventResponse>,
}

impl From<SpecDetail> for SpecDetailResponse {
    fn from(d: SpecDetail) -> Self {
        Self {
            spec: d.spec.into(),
            criteria: d.criteria.into_iter().map(Into::into).collect(),
            events: d.events.into_iter().map(Into::into).collect(),
        }
    }
}
