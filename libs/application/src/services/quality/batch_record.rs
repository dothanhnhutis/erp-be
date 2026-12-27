use chrono::{DateTime, Duration, Utc};
use domain::{
    entities::quality::{
        QualityDoc,
        batch_record::{BatchRecordDetail, BatchStepPlan},
    },
    permissions::{BomUpdate, BomView, LotQc, ProductionOrderUpdate, ProductionOrderView},
    repositories::{
        RepoError,
        quality::{
            QualityRefusal, Refusable,
            batch_record::{BatchRecordNotes, BatchRecordRepo, StepResult},
        },
    },
};
use uuid::Uuid;

use super::{VALUE_LIMIT, not_found, require_reason, require_user, spec::criterion, text, unwrap};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        production::ReasonRequest,
        quality::{
            RevisionRequest,
            batch_record::{
                BatchRecordDetailResponse, BatchRecordListQuery, BatchRecordResponse,
                CheckStepRequest, CreateBatchRecordRequest, RecordStepRequest, ReplaceStepsRequest,
                StepPlanRequest, StepPlanResponse, UpdateBatchRecordRequest,
            },
        },
    },
    errors::AppError,
    services::{master_data::check_decimal, production::bom::BOM_NOT_FOUND},
};

const DOC: QualityDoc = QualityDoc::BatchRecord;
const MAX_STEPS: usize = 200;
const CLOCK_SKEW_MINUTES: i64 = 5;

pub const TOO_MANY_STEPS: &str = "Mỗi công thức tối đa 200 bước";
pub const INVALID_VALUE: &str =
    "Kết quả đo phải từ 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const END_BEFORE_START: &str = "Giờ kết thúc không được trước giờ bắt đầu";
pub const TIME_IN_FUTURE: &str = "Giờ bắt đầu, giờ kết thúc không được sau thời điểm hiện tại";

fn step_plan(line: usize, req: StepPlanRequest) -> Result<BatchStepPlan, AppError> {
    Ok(BatchStepPlan {
        section: req.section,
        criterion: criterion("Bước", line, req.criterion)?,
    })
}

fn step_result(req: RecordStepRequest, now: DateTime<Utc>) -> Result<StepResult, AppError> {
    let latest = now + Duration::minutes(CLOCK_SKEW_MINUTES);
    if [req.started_at, req.ended_at]
        .into_iter()
        .flatten()
        .any(|t| t > latest)
    {
        return Err(AppError::Validation(TIME_IN_FUTURE.into()));
    }
    if let (Some(start), Some(end)) = (req.started_at, req.ended_at)
        && end < start
    {
        return Err(AppError::Validation(END_BEFORE_START.into()));
    }
    Ok(StepResult {
        value: req
            .value
            .map(|v| check_decimal(v, VALUE_LIMIT, INVALID_VALUE))
            .transpose()?,
        observed: text(req.observed),
        passed: req.passed,
        equipment: text(req.equipment),
        started_at: req.started_at,
        ended_at: req.ended_at,
        correction_reason: text(req.reason),
    })
}

fn done(
    written: Result<Refusable<BatchRecordDetail>, RepoError>,
    actor: &Actor,
    what: &'static str,
) -> Result<BatchRecordDetailResponse, AppError> {
    let detail = unwrap(DOC, written?)?;
    tracing::info!(
        actor = %actor.audit_id(), record = %detail.record.record_number,
        order = %detail.record.order.order_number, "{what}"
    );
    Ok(detail.into())
}

pub struct BatchRecordService<R: BatchRecordRepo> {
    repo: R,
}

impl<R: BatchRecordRepo> BatchRecordService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn plan(
        &self,
        _granted: Granted<BomView>,
        bom_id: Uuid,
    ) -> Result<Vec<StepPlanResponse>, AppError> {
        let steps = self
            .repo
            .plan(bom_id)
            .await?
            .ok_or_else(|| AppError::NotFound(BOM_NOT_FOUND.into()))?;
        Ok(steps.into_iter().map(Into::into).collect())
    }

    pub async fn replace_plan(
        &self,
        _granted: Granted<BomUpdate>,
        actor: &Actor,
        bom_id: Uuid,
        req: ReplaceStepsRequest,
    ) -> Result<Vec<StepPlanResponse>, AppError> {
        let user = require_user(actor)?;
        if req.steps.len() > MAX_STEPS {
            return Err(AppError::Validation(TOO_MANY_STEPS.into()));
        }
        let steps = (1..)
            .zip(req.steps)
            .map(|(line, s)| step_plan(line, s))
            .collect::<Result<Vec<_>, _>>()?;
        let saved = match self
            .repo
            .replace_plan(bom_id, req.revision, steps, user)
            .await?
        {
            Err(QualityRefusal::NotFound) => {
                return Err(AppError::NotFound(BOM_NOT_FOUND.into()));
            }
            other => unwrap(DOC, other)?,
        };
        tracing::info!(
            actor = %actor.audit_id(), %bom_id, steps = saved.len(),
            "đã sửa các bước sản xuất của công thức"
        );
        Ok(saved.into_iter().map(Into::into).collect())
    }

    pub async fn list(
        &self,
        _granted: Granted<ProductionOrderView>,
        query: BatchRecordListQuery,
    ) -> Result<Page<BatchRecordResponse>, AppError> {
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
        _granted: Granted<ProductionOrderView>,
        id: Uuid,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| not_found(DOC))
    }

    pub async fn create(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        req: CreateBatchRecordRequest,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.create(req.order_id, user).await,
            actor,
            "đã lập hồ sơ lô",
        )
    }

    pub async fn update(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateBatchRecordRequest,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        let user = require_user(actor)?;
        let notes = BatchRecordNotes {
            notes: text(req.notes),
            yield_notes: text(req.yield_notes),
        };
        done(
            self.repo.update(id, req.revision, notes, user).await,
            actor,
            "đã sửa ghi chú hồ sơ lô",
        )
    }

    pub async fn add_step(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        req: StepPlanRequest,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        let user = require_user(actor)?;
        let step = step_plan(1, req)?;
        done(
            self.repo.add_step(id, step, user).await,
            actor,
            "đã thêm bước vào hồ sơ lô",
        )
    }

    pub async fn remove_step(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        step_id: Uuid,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.remove_step(id, step_id, user).await,
            actor,
            "đã xoá bước khỏi hồ sơ lô",
        )
    }

    pub async fn record_step(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        id: Uuid,
        step_id: Uuid,
        req: RecordStepRequest,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        let user = require_user(actor)?;
        let result = step_result(req, Utc::now())?;
        done(
            self.repo.record_step(id, step_id, result, user).await,
            actor,
            "đã ghi bước của hồ sơ lô",
        )
    }

    pub async fn check_step(
        &self,
        actor: &Actor,
        id: Uuid,
        step_id: Uuid,
        req: CheckStepRequest,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        if actor.require::<LotQc>().is_err() {
            actor.require::<ProductionOrderUpdate>()?;
        }
        let user = require_user(actor)?;
        done(
            self.repo.check_step(id, step_id, req.done_at, user).await,
            actor,
            "đã kiểm bước của hồ sơ lô",
        )
    }

    pub async fn submit(
        &self,
        _granted: Granted<ProductionOrderUpdate>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.submit(id, user).await,
            actor,
            "đã gửi duyệt hồ sơ lô",
        )
    }

    pub async fn approve(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: RevisionRequest,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.approve(id, req.revision, user).await,
            actor,
            "đã duyệt hồ sơ lô",
        )
    }

    pub async fn reject(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<BatchRecordDetailResponse, AppError> {
        let user = require_user(actor)?;
        let reason = require_reason(&req)?;
        done(
            self.repo.reject(id, reason, user).await,
            actor,
            "đã trả lại hồ sơ lô",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_times_must_be_past_and_in_order() {
        let now = DateTime::UNIX_EPOCH + Duration::hours(10);
        let at = |h| Some(DateTime::UNIX_EPOCH + Duration::hours(h));
        let check = |start, end| {
            step_result(
                RecordStepRequest {
                    started_at: start,
                    ended_at: end,
                    observed: Some(" Tan hết ".into()),
                    ..RecordStepRequest::default()
                },
                now,
            )
        };
        let message = |r: Result<StepResult, AppError>| match r {
            Err(AppError::Validation(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(message(check(at(9), at(11))), TIME_IN_FUTURE);
        assert_eq!(message(check(at(9), at(8))), END_BEFORE_START);
        let ok = check(at(8), at(10)).unwrap();
        assert_eq!(ok.observed.as_deref(), Some("Tan hết"));
    }
}
