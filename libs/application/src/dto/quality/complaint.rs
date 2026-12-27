use chrono::NaiveDate;
use domain::{
    entities::quality::{
        DocStatus,
        case::Severity,
        complaint::{Complaint, ComplaintFilter},
    },
    pagination::PageRequest,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::case::{CaseLotResponse, CodeRefResponse};
use crate::dto::pagination::{normalize_search, page_request};

#[derive(Debug, Deserialize, Validate)]
pub struct ComplaintListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<DocStatus>,
    pub severity: Option<Severity>,
    pub customer_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
}

impl ComplaintListQuery {
    pub fn into_filter(self) -> (ComplaintFilter, PageRequest) {
        (
            ComplaintFilter {
                q: normalize_search(self.q),
                status: self.status,
                severity: self.severity,
                customer_id: self.customer_id,
                item_id: self.item_id,
                lot_id: self.lot_id,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ComplaintRequest {
    pub severity: Severity,
    #[validate(length(min = 1, max = 255, message = "Tóm tắt từ 1 đến 255 ký tự"))]
    pub title: String,
    pub received_on: NaiveDate,
    pub customer_id: Option<Uuid>,
    #[validate(length(max = 500, message = "Người khiếu nại tối đa 500 ký tự"))]
    pub contact: Option<String>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    #[validate(length(max = 100, message = "Số lượng bị khiếu nại tối đa 100 ký tự"))]
    pub qty_text: Option<String>,
    #[validate(length(
        min = 1,
        max = 2000,
        message = "Nội dung khiếu nại từ 1 đến 2000 ký tự"
    ))]
    pub description: String,
    #[validate(length(max = 2000, message = "Kết quả điều tra tối đa 2000 ký tự"))]
    pub investigation: Option<String>,
    pub justified: Option<bool>,
    #[validate(length(max = 2000, message = "Nguyên nhân tối đa 2000 ký tự"))]
    pub root_cause: Option<String>,
    #[validate(length(max = 2000, message = "Cách xử lý tối đa 2000 ký tự"))]
    pub corrective_action: Option<String>,
    pub recall_needed: Option<bool>,
    #[validate(length(max = 2000, message = "Nội dung trả lời khách tối đa 2000 ký tự"))]
    pub reply: Option<String>,
    pub replied_on: Option<NaiveDate>,
}

#[derive(Debug, Serialize)]
pub struct ComplaintResponse {
    pub severity: Severity,
    pub title: String,
    pub received_on: NaiveDate,
    pub customer: Option<CodeRefResponse>,
    pub item: Option<CodeRefResponse>,
    pub lot: Option<CaseLotResponse>,
    pub contact: Option<String>,
    pub qty_text: Option<String>,
    pub description: String,
    pub investigation: Option<String>,
    pub justified: Option<bool>,
    pub root_cause: Option<String>,
    pub corrective_action: Option<String>,
    pub recall_needed: Option<bool>,
    pub reply: Option<String>,
    pub replied_on: Option<NaiveDate>,
}

impl From<Complaint> for ComplaintResponse {
    fn from(c: Complaint) -> Self {
        let t = c.text;
        Self {
            severity: t.severity,
            title: t.title,
            received_on: t.received_on,
            customer: c.customer.map(Into::into),
            item: c.item.map(Into::into),
            lot: c.lot.map(Into::into),
            contact: t.contact,
            qty_text: t.qty_text,
            description: t.description,
            investigation: t.investigation,
            justified: t.justified,
            root_cause: t.root_cause,
            corrective_action: t.corrective_action,
            recall_needed: t.recall_needed,
            reply: t.reply,
            replied_on: t.replied_on,
        }
    }
}
