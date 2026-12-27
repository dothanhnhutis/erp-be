use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        quality::test_report::{
            TestReportDetail, TestReportRecord, TestReportStatus, TestResultLine,
        },
        stock::{LotStatus, ReevaluationResult},
    },
    pagination::PageRequest,
    repositories::quality::test_report::TestReportFilter,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::{SignatureResponse, spec::CriterionResponse};
use crate::dto::{
    auth::serialize_dt_to_3millis,
    document_event::DocumentEventResponse,
    pagination::{normalize_search, page_request},
    purchasing::{ItemRefResponse, UserRefResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct TestReportListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub lot_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub status: Option<TestReportStatus>,
    pub result: Option<ReevaluationResult>,
}

impl TestReportListQuery {
    pub fn into_filter(self) -> (TestReportFilter, PageRequest) {
        (
            TestReportFilter {
                q: normalize_search(self.q),
                lot_id: self.lot_id,
                item_id: self.item_id,
                status: self.status,
                result: self.result,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateTestReportRequest {
    pub lot_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct TestResultRequest {
    pub line_no: i32,
    pub value: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi nhận thực tế tối đa 500 ký tự"))]
    pub observed: Option<String>,
    pub passed: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateTestReportRequest {
    pub revision: i32,
    pub sampled_on: Option<NaiveDate>,
    #[validate(length(max = 255, message = "Người lấy mẫu tối đa 255 ký tự"))]
    pub sampled_by: Option<String>,
    #[validate(length(max = 100, message = "Lượng mẫu tối đa 100 ký tự"))]
    pub sample_qty: Option<String>,
    pub tested_on: Option<NaiveDate>,
    #[validate(length(max = 255, message = "Tên đơn vị kiểm nghiệm tối đa 255 ký tự"))]
    pub lab_name: Option<String>,
    #[validate(length(
        max = 100,
        message = "Số phiếu của đơn vị kiểm nghiệm tối đa 100 ký tự"
    ))]
    pub lab_report_no: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[validate(nested)]
    pub results: Vec<TestResultRequest>,
}

#[derive(Debug, Serialize)]
pub struct ReportLotResponse {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
}

#[derive(Debug, Serialize)]
pub struct TestReportResponse {
    pub id: Uuid,
    pub report_number: String,
    pub lot: ReportLotResponse,
    pub item: ItemRefResponse,
    pub spec_id: Uuid,
    pub spec_version: i32,
    pub revision: i32,
    pub status: TestReportStatus,
    pub result: Option<ReevaluationResult>,
    pub sampled_on: Option<NaiveDate>,
    pub sampled_by: Option<String>,
    pub sample_qty: Option<String>,
    pub tested_on: Option<NaiveDate>,
    pub lab_name: Option<String>,
    pub lab_report_no: Option<String>,
    pub notes: Option<String>,
    pub review_notes: Option<String>,
    pub cancel_reason: Option<String>,
    pub created_by: UserRefResponse,
    pub submitted: Option<SignatureResponse>,
    pub approved: Option<SignatureResponse>,
    pub cancelled: Option<SignatureResponse>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<TestReportRecord> for TestReportResponse {
    fn from(r: TestReportRecord) -> Self {
        Self {
            id: r.id,
            report_number: r.report_number,
            lot: ReportLotResponse {
                id: r.lot.id,
                lot_code: r.lot.lot_code,
                status: r.lot.status,
            },
            item: r.item.into(),
            spec_id: r.spec_id,
            spec_version: r.spec_version,
            revision: r.revision,
            status: r.status,
            result: r.result,
            sampled_on: r.sampled_on,
            sampled_by: r.sampled_by,
            sample_qty: r.sample_qty,
            tested_on: r.tested_on,
            lab_name: r.lab_name,
            lab_report_no: r.lab_report_no,
            notes: r.notes,
            review_notes: r.review_notes,
            cancel_reason: r.cancel_reason,
            created_by: r.created_by.into(),
            submitted: r.submitted.map(Into::into),
            approved: r.approved.map(Into::into),
            cancelled: r.cancelled.map(Into::into),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TestResultResponse {
    pub line_no: i32,
    #[serde(flatten)]
    pub criterion: CriterionResponse,
    pub value: Option<Decimal>,
    pub observed: Option<String>,
    pub passed: Option<bool>,
}

impl From<TestResultLine> for TestResultResponse {
    fn from(r: TestResultLine) -> Self {
        Self {
            line_no: r.line_no,
            criterion: r.criterion.into(),
            value: r.value.map(|v| v.normalize()),
            observed: r.observed,
            passed: r.passed,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TestReportDetailResponse {
    #[serde(flatten)]
    pub report: TestReportResponse,
    pub sampling: Option<String>,
    pub results: Vec<TestResultResponse>,
    pub events: Vec<DocumentEventResponse>,
}

impl From<TestReportDetail> for TestReportDetailResponse {
    fn from(d: TestReportDetail) -> Self {
        Self {
            report: d.report.into(),
            sampling: d.sampling,
            results: d.results.into_iter().map(Into::into).collect(),
            events: d.events.into_iter().map(Into::into).collect(),
        }
    }
}
