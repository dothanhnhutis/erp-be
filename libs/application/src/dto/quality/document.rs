use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::quality::{
        DocStatus,
        document::{ControlledDocument, ControlledDocumentFilter, DocumentCategory, DocumentRef},
    },
    pagination::PageRequest,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::pagination::{normalize_search, page_request, serialize_opt_dt_to_3millis};

#[derive(Debug, Deserialize, Validate)]
pub struct ControlledDocumentListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<DocStatus>,
    pub category: Option<DocumentCategory>,
    pub current: Option<bool>,
}

impl ControlledDocumentListQuery {
    pub fn into_filter(self) -> (ControlledDocumentFilter, PageRequest) {
        (
            ControlledDocumentFilter {
                q: normalize_search(self.q),
                status: self.status,
                category: self.category,
                current: self.current,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ControlledDocumentRequest {
    #[validate(length(min = 1, max = 50, message = "Mã tài liệu từ 1 đến 50 ký tự"))]
    pub code: String,
    pub category: DocumentCategory,
    #[validate(length(min = 1, max = 255, message = "Tên tài liệu từ 1 đến 255 ký tự"))]
    pub title: String,
    #[validate(length(max = 255, message = "Bộ phận phụ trách tối đa 255 ký tự"))]
    pub owner: Option<String>,
    #[validate(length(max = 2000, message = "Nội dung thay đổi tối đa 2000 ký tự"))]
    pub change_summary: Option<String>,
    pub effective_on: Option<NaiveDate>,
    pub review_on: Option<NaiveDate>,
    pub training_required: bool,
}

#[derive(Debug, Serialize)]
pub struct ControlledDocumentResponse {
    pub code: String,
    pub version: i32,
    pub category: DocumentCategory,
    pub title: String,
    pub owner: Option<String>,
    pub change_summary: Option<String>,
    pub effective_on: Option<NaiveDate>,
    pub review_on: Option<NaiveDate>,
    pub training_required: bool,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub superseded_at: Option<DateTime<Utc>>,
    pub file_count: i64,
    pub training_count: i64,
}

impl From<ControlledDocument> for ControlledDocumentResponse {
    fn from(d: ControlledDocument) -> Self {
        let c = d.content;
        Self {
            code: c.code,
            version: d.version,
            category: c.category,
            title: c.title,
            owner: c.owner,
            change_summary: c.change_summary,
            effective_on: c.effective_on,
            review_on: c.review_on,
            training_required: c.training_required,
            superseded_at: d.superseded_at,
            file_count: d.file_count,
            training_count: d.training_count,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DocumentRefResponse {
    pub id: Uuid,
    pub code: String,
    pub version: i32,
    pub title: String,
}

impl From<DocumentRef> for DocumentRefResponse {
    fn from(d: DocumentRef) -> Self {
        Self {
            id: d.id,
            code: d.code,
            version: d.version,
            title: d.title,
        }
    }
}
