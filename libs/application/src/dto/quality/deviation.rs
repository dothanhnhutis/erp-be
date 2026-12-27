use chrono::NaiveDate;
use domain::{
    entities::quality::{
        DocStatus,
        case::Severity,
        deviation::{Deviation, DeviationArea, DeviationFilter, DeviationOrder, Disposition},
    },
    pagination::PageRequest,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::case::CaseLotResponse;
use crate::dto::pagination::{normalize_search, page_request};

#[derive(Debug, Deserialize, Validate)]
pub struct DeviationListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<DocStatus>,
    pub severity: Option<Severity>,
    pub lot_id: Option<Uuid>,
    pub order_id: Option<Uuid>,
}

impl DeviationListQuery {
    pub fn into_filter(self) -> (DeviationFilter, PageRequest) {
        (
            DeviationFilter {
                q: normalize_search(self.q),
                status: self.status,
                severity: self.severity,
                lot_id: self.lot_id,
                order_id: self.order_id,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct DeviationRequest {
    pub area: DeviationArea,
    pub severity: Severity,
    #[validate(length(min = 1, max = 255, message = "Tóm tắt từ 1 đến 255 ký tự"))]
    pub title: String,
    pub occurred_on: NaiveDate,
    #[validate(length(min = 1, max = 2000, message = "Mô tả sự việc từ 1 đến 2000 ký tự"))]
    pub description: String,
    pub order_id: Option<Uuid>,
    #[validate(length(max = 100, message = "Mỗi phiếu tối đa 100 lô"))]
    pub lot_ids: Vec<Uuid>,
    #[validate(length(max = 2000, message = "Xử lý ngay tối đa 2000 ký tự"))]
    pub containment: Option<String>,
    #[validate(length(max = 2000, message = "Đánh giá ảnh hưởng tối đa 2000 ký tự"))]
    pub impact: Option<String>,
    #[validate(length(max = 2000, message = "Nguyên nhân tối đa 2000 ký tự"))]
    pub root_cause: Option<String>,
    #[validate(length(max = 2000, message = "Hành động khắc phục tối đa 2000 ký tự"))]
    pub corrective_action: Option<String>,
    #[validate(length(max = 2000, message = "Hành động phòng ngừa tối đa 2000 ký tự"))]
    pub preventive_action: Option<String>,
    pub disposition: Option<Disposition>,
}

#[derive(Debug, Serialize)]
pub struct DeviationOrderResponse {
    pub id: Uuid,
    pub order_number: String,
    pub batch_no: String,
}

impl From<DeviationOrder> for DeviationOrderResponse {
    fn from(o: DeviationOrder) -> Self {
        Self {
            id: o.id,
            order_number: o.order_number,
            batch_no: o.batch_no,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DeviationResponse {
    pub area: DeviationArea,
    pub severity: Severity,
    pub title: String,
    pub occurred_on: NaiveDate,
    pub description: String,
    pub order: Option<DeviationOrderResponse>,
    pub lots: Vec<CaseLotResponse>,
    pub containment: Option<String>,
    pub impact: Option<String>,
    pub root_cause: Option<String>,
    pub corrective_action: Option<String>,
    pub preventive_action: Option<String>,
    pub disposition: Option<Disposition>,
}

impl From<Deviation> for DeviationResponse {
    fn from(d: Deviation) -> Self {
        let t = d.text;
        Self {
            area: t.area,
            severity: t.severity,
            title: t.title,
            occurred_on: t.occurred_on,
            description: t.description,
            order: d.order.map(Into::into),
            lots: d.lots.into_iter().map(Into::into).collect(),
            containment: t.containment,
            impact: t.impact,
            root_cause: t.root_cause,
            corrective_action: t.corrective_action,
            preventive_action: t.preventive_action,
            disposition: t.disposition,
        }
    }
}
