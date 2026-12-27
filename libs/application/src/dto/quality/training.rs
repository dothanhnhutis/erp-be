use chrono::NaiveDate;
use domain::{
    entities::quality::{
        DocStatus,
        training::{Attendee, Training, TrainingFilter},
    },
    pagination::PageRequest,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::document::DocumentRefResponse;
use crate::dto::pagination::{normalize_search, page_request};

#[derive(Debug, Deserialize, Validate)]
pub struct TrainingListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<DocStatus>,
    pub document_id: Option<Uuid>,
}

impl TrainingListQuery {
    pub fn into_filter(self) -> (TrainingFilter, PageRequest) {
        (
            TrainingFilter {
                q: normalize_search(self.q),
                status: self.status,
                document_id: self.document_id,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct TrainingRequest {
    #[validate(length(min = 1, max = 255, message = "Chủ đề từ 1 đến 255 ký tự"))]
    pub title: String,
    pub held_on: NaiveDate,
    #[validate(length(max = 255, message = "Người đào tạo tối đa 255 ký tự"))]
    pub trainer: Option<String>,
    pub document_id: Option<Uuid>,
    #[validate(length(max = 2000, message = "Nội dung đào tạo tối đa 2000 ký tự"))]
    pub content: Option<String>,
    #[validate(length(max = 1000, message = "Cách đánh giá tối đa 1000 ký tự"))]
    pub assessment: Option<String>,
    #[validate(length(max = 200, message = "Mỗi hồ sơ tối đa 200 người dự"))]
    pub attendees: Vec<Attendee>,
}

#[derive(Debug, Serialize)]
pub struct TrainingResponse {
    pub title: String,
    pub held_on: NaiveDate,
    pub trainer: Option<String>,
    pub document: Option<DocumentRefResponse>,
    pub content: Option<String>,
    pub assessment: Option<String>,
    pub attendees: Vec<Attendee>,
}

impl From<Training> for TrainingResponse {
    fn from(r: Training) -> Self {
        let t = r.text;
        Self {
            title: t.title,
            held_on: t.held_on,
            trainer: t.trainer,
            document: r.document.map(Into::into),
            content: t.content,
            assessment: t.assessment,
            attendees: t.attendees,
        }
    }
}
