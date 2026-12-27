use chrono::NaiveDate;
use domain::{
    entities::quality::{
        DocStatus,
        internal_audit::{Finding, InternalAudit, InternalAuditFilter},
    },
    pagination::PageRequest,
};
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::dto::pagination::{normalize_search, page_request};

#[derive(Debug, Deserialize, Validate)]
pub struct InternalAuditListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<DocStatus>,
}

impl InternalAuditListQuery {
    pub fn into_filter(self) -> (InternalAuditFilter, PageRequest) {
        (
            InternalAuditFilter {
                q: normalize_search(self.q),
                status: self.status,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct InternalAuditRequest {
    #[validate(length(min = 1, max = 255, message = "Tên đợt từ 1 đến 255 ký tự"))]
    pub title: String,
    #[validate(length(min = 1, max = 2000, message = "Phạm vi từ 1 đến 2000 ký tự"))]
    pub scope: String,
    pub planned_on: NaiveDate,
    pub held_on: Option<NaiveDate>,
    #[validate(length(max = 500, message = "Người kiểm tra tối đa 500 ký tự"))]
    pub auditors: Option<String>,
    #[validate(length(max = 200, message = "Mỗi đợt tối đa 200 điểm phát hiện"))]
    pub findings: Vec<Finding>,
    #[validate(length(max = 2000, message = "Kết luận tối đa 2000 ký tự"))]
    pub conclusion: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct InternalAuditResponse {
    pub title: String,
    pub scope: String,
    pub planned_on: NaiveDate,
    pub held_on: Option<NaiveDate>,
    pub auditors: Option<String>,
    pub findings: Vec<Finding>,
    pub conclusion: Option<String>,
}

impl From<InternalAudit> for InternalAuditResponse {
    fn from(a: InternalAudit) -> Self {
        Self {
            title: a.title,
            scope: a.scope,
            planned_on: a.planned_on,
            held_on: a.held_on,
            auditors: a.auditors,
            findings: a.findings,
            conclusion: a.conclusion,
        }
    }
}
