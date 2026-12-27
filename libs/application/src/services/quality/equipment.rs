use chrono::{DateTime, Duration, Utc};
use domain::{
    entities::{
        quality::{
            QualityDoc,
            equipment::{Equipment, EquipmentContent, EquipmentLogKind},
        },
        scheduled_job::vn_date,
    },
    permissions::LotQc,
    repositories::{
        RepoError,
        quality::{
            Refusable,
            equipment::{EquipmentRepo, NewEquipmentLog},
        },
    },
};
use uuid::Uuid;

use super::{case::needed, may_write, not_found, require_user, text, unwrap};
use crate::{
    authz::{Actor, FORBIDDEN_MESSAGE, Granted},
    dto::{
        pagination::{Page, page_request},
        quality::{
            case::UpdateCaseRequest,
            equipment::{
                EquipmentListQuery, EquipmentLogListQuery, EquipmentLogRequest,
                EquipmentLogResponse, EquipmentRequest, EquipmentResponse,
            },
        },
    },
    errors::AppError,
    services::master_data::normalize_code,
};

const DOC: QualityDoc = QualityDoc::Equipment;
const CODE_MAX_CHARS: usize = 50;
const CLOCK_SKEW_MINUTES: i64 = 5;

pub const TIME_IN_FUTURE: &str = "Thời điểm làm không được sau hiện tại";
pub const NO_NEXT_DUE: &str =
    "Hạn lần tới chỉ dùng cho hiệu chuẩn hoặc bảo trì đạt, và phải sau ngày làm";

fn content(req: EquipmentRequest) -> Result<EquipmentContent, AppError> {
    Ok(EquipmentContent {
        code: normalize_code(&req.code, CODE_MAX_CHARS)?,
        name: needed(req.name, "tên thiết bị")?,
        kind: req.kind,
        location: text(req.location),
        model: text(req.model),
        serial_no: text(req.serial_no),
        limits: text(req.limits),
        calibration_days: req.calibration_days,
        maintenance_days: req.maintenance_days,
        notes: text(req.notes),
        is_active: req.is_active,
    })
}

fn new_log(req: EquipmentLogRequest, now: DateTime<Utc>) -> Result<NewEquipmentLog, AppError> {
    if req.performed_at > now + Duration::minutes(CLOCK_SKEW_MINUTES) {
        return Err(AppError::Validation(TIME_IN_FUTURE.into()));
    }
    let periodic = matches!(
        req.kind,
        EquipmentLogKind::Calibration | EquipmentLogKind::Maintenance
    );
    if let Some(due) = req.next_due_on
        && (!periodic || !req.passed || due <= vn_date(req.performed_at))
    {
        return Err(AppError::Validation(NO_NEXT_DUE.into()));
    }
    Ok(NewEquipmentLog {
        kind: req.kind,
        performed_at: req.performed_at,
        details: needed(req.details, "nội dung đã làm")?,
        reading: text(req.reading),
        passed: req.passed,
        next_due_on: req.next_due_on,
    })
}

fn done(
    written: Result<Refusable<Equipment>, RepoError>,
    actor: &Actor,
    what: &'static str,
) -> Result<EquipmentResponse, AppError> {
    let saved = unwrap(DOC, written?)?;
    tracing::info!(actor = %actor.audit_id(), equipment = %saved.content.code, "{what}");
    Ok(saved.into())
}

fn recorder(actor: &Actor) -> Result<Uuid, AppError> {
    if !may_write(actor, DOC) {
        return Err(AppError::Forbidden(FORBIDDEN_MESSAGE.into()));
    }
    require_user(actor)
}

pub struct EquipmentService<R: EquipmentRepo> {
    repo: R,
}

impl<R: EquipmentRepo> EquipmentService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        query: EquipmentListQuery,
    ) -> Result<Page<EquipmentResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(&self, id: Uuid) -> Result<EquipmentResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| not_found(DOC))
    }

    pub async fn create(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        req: EquipmentRequest,
    ) -> Result<EquipmentResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.create(content(req)?, user).await,
            actor,
            "đã thêm thiết bị",
        )
    }

    pub async fn update(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: UpdateCaseRequest<EquipmentRequest>,
    ) -> Result<EquipmentResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo
                .update(id, req.revision, content(req.content)?, user)
                .await,
            actor,
            "đã sửa thiết bị",
        )
    }

    pub async fn logs(
        &self,
        id: Uuid,
        query: EquipmentLogListQuery,
    ) -> Result<Page<EquipmentLogResponse>, AppError> {
        let page = page_request(query.page, query.page_size);
        let paged = self.repo.logs(id, query.kind, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn add_log(
        &self,
        actor: &Actor,
        id: Uuid,
        req: EquipmentLogRequest,
    ) -> Result<EquipmentResponse, AppError> {
        let user = recorder(actor)?;
        let log = new_log(req, Utc::now())?;
        done(
            self.repo.add_log(id, log, user).await,
            actor,
            "đã ghi nhật ký thiết bị",
        )
    }

    pub async fn check_log(
        &self,
        actor: &Actor,
        id: Uuid,
        log_id: Uuid,
    ) -> Result<EquipmentResponse, AppError> {
        let user = recorder(actor)?;
        done(
            self.repo.check_log(id, log_id, user).await,
            actor,
            "đã kiểm nhật ký thiết bị",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_due_dates_belong_to_passed_periodic_work() {
        let now = DateTime::UNIX_EPOCH + Duration::days(10) - Duration::hours(1);
        let day = |d| (DateTime::UNIX_EPOCH + Duration::days(d)).date_naive();
        let log = |kind, passed, next_due_on| {
            new_log(
                EquipmentLogRequest {
                    kind,
                    performed_at: now,
                    details: "Cân chuẩn 1 kg".into(),
                    reading: None,
                    passed,
                    next_due_on,
                },
                now,
            )
        };
        assert!(log(EquipmentLogKind::Calibration, true, Some(day(100))).is_ok());
        assert!(log(EquipmentLogKind::Calibration, true, Some(day(10))).is_err());
        assert!(log(EquipmentLogKind::Calibration, false, Some(day(100))).is_err());
        assert!(log(EquipmentLogKind::Cleaning, true, Some(day(100))).is_err());
        assert!(log(EquipmentLogKind::Cleaning, false, None).is_ok());
    }
}
