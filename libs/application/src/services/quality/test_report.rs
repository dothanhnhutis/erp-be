use chrono::NaiveDate;
use domain::{
    entities::quality::{QualityDoc, test_report::TestReportDetail},
    permissions::{LotQc, StockView},
    repositories::{
        RepoError,
        quality::{
            Refusable,
            test_report::{TestReportContent, TestReportRepo, TestResultInput},
        },
    },
};
use uuid::Uuid;

use super::{LOT_NOT_FOUND, VALUE_LIMIT, not_found, require_reason, require_user, text, unwrap};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        production::ReasonRequest,
        quality::{
            ReleaseCheckResponse, RevisionRequest,
            test_report::{
                CreateTestReportRequest, TestReportDetailResponse, TestReportListQuery,
                TestReportResponse, UpdateTestReportRequest,
            },
        },
    },
    errors::AppError,
    services::{master_data::check_decimal, stock::today_vn},
};

const DOC: QualityDoc = QualityDoc::LotTestReport;

pub const INVALID_VALUE: &str =
    "Kết quả đo phải từ 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const DATE_IN_FUTURE: &str = "Ngày lấy mẫu, ngày kiểm không được sau hôm nay";
pub const TESTED_BEFORE_SAMPLED: &str = "Ngày kiểm không được trước ngày lấy mẫu";

fn content(req: UpdateTestReportRequest, today: NaiveDate) -> Result<TestReportContent, AppError> {
    if [req.sampled_on, req.tested_on]
        .into_iter()
        .flatten()
        .any(|d| d > today)
    {
        return Err(AppError::Validation(DATE_IN_FUTURE.into()));
    }
    if let (Some(sampled), Some(tested)) = (req.sampled_on, req.tested_on)
        && tested < sampled
    {
        return Err(AppError::Validation(TESTED_BEFORE_SAMPLED.into()));
    }
    Ok(TestReportContent {
        sampled_on: req.sampled_on,
        sampled_by: text(req.sampled_by),
        sample_qty: text(req.sample_qty),
        tested_on: req.tested_on,
        lab_name: text(req.lab_name),
        lab_report_no: text(req.lab_report_no),
        notes: text(req.notes),
        results: req
            .results
            .into_iter()
            .map(|r| {
                Ok(TestResultInput {
                    line_no: r.line_no,
                    value: r
                        .value
                        .map(|v| check_decimal(v, VALUE_LIMIT, INVALID_VALUE))
                        .transpose()?,
                    observed: text(r.observed),
                    passed: r.passed,
                })
            })
            .collect::<Result<_, AppError>>()?,
    })
}

fn done(
    written: Result<Refusable<TestReportDetail>, RepoError>,
    actor: &Actor,
    what: &'static str,
) -> Result<TestReportDetailResponse, AppError> {
    let detail = unwrap(DOC, written?)?;
    tracing::info!(
        actor = %actor.audit_id(), report = %detail.report.report_number,
        lot_code = %detail.report.lot.lot_code, "{what}"
    );
    Ok(detail.into())
}

pub struct TestReportService<R: TestReportRepo> {
    repo: R,
}

impl<R: TestReportRepo> TestReportService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockView>,
        query: TestReportListQuery,
    ) -> Result<Page<TestReportResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<StockView>,
        id: Uuid,
    ) -> Result<TestReportDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| not_found(DOC))
    }

    pub async fn release_check(
        &self,
        _granted: Granted<StockView>,
        lot_id: Uuid,
    ) -> Result<ReleaseCheckResponse, AppError> {
        self.repo
            .release_check(lot_id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(LOT_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        req: CreateTestReportRequest,
    ) -> Result<TestReportDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.create(req.lot_id, user).await,
            actor,
            "đã lập phiếu kiểm nghiệm",
        )
    }

    pub async fn update(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: UpdateTestReportRequest,
    ) -> Result<TestReportDetailResponse, AppError> {
        let user = require_user(actor)?;
        let revision = req.revision;
        let content = content(req, today_vn())?;
        done(
            self.repo.update(id, revision, content, user).await,
            actor,
            "đã ghi kết quả phiếu kiểm nghiệm",
        )
    }

    pub async fn submit(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<TestReportDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.submit(id, user).await,
            actor,
            "đã gửi duyệt phiếu kiểm nghiệm",
        )
    }

    pub async fn approve(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: RevisionRequest,
    ) -> Result<TestReportDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.approve(id, req.revision, user).await,
            actor,
            "đã duyệt phiếu kiểm nghiệm",
        )
    }

    pub async fn reject(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<TestReportDetailResponse, AppError> {
        let user = require_user(actor)?;
        let reason = require_reason(&req)?;
        done(
            self.repo.reject(id, reason, user).await,
            actor,
            "đã trả lại phiếu kiểm nghiệm",
        )
    }

    pub async fn cancel(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<TestReportDetailResponse, AppError> {
        let user = require_user(actor)?;
        let reason = require_reason(&req)?;
        done(
            self.repo.cancel(id, reason, user).await,
            actor,
            "đã huỷ phiếu kiểm nghiệm",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_must_be_past_and_in_order() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d);
        let req = |sampled, tested| UpdateTestReportRequest {
            revision: 1,
            sampled_on: sampled,
            sampled_by: Some(" An ".into()),
            sample_qty: None,
            tested_on: tested,
            lab_name: None,
            lab_report_no: None,
            notes: None,
            results: vec![],
        };
        let today = day(20).unwrap();
        let err = |r| match content(r, today) {
            Err(AppError::Validation(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(err(req(day(21), None)), DATE_IN_FUTURE);
        assert_eq!(err(req(day(19), day(18))), TESTED_BEFORE_SAMPLED);
        let ok = content(req(day(19), day(20)), today).unwrap();
        assert_eq!(ok.sampled_by.as_deref(), Some("An"));
    }
}
