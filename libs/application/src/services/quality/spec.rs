use domain::{
    entities::quality::{
        QualityDoc,
        spec::{Criterion, CriterionKind, SpecDetail},
    },
    permissions::{ItemView, LotQc},
    repositories::{
        RepoError,
        quality::{
            Refusable,
            spec::{SpecContent, SpecRepo},
        },
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{VALUE_LIMIT, not_found, require_reason, require_user, text, unwrap};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        production::ReasonRequest,
        quality::{
            RevisionRequest,
            spec::{
                CreateSpecRequest, CriterionRequest, SpecDetailResponse, SpecListQuery,
                SpecResponse, UpdateSpecRequest,
            },
        },
    },
    errors::AppError,
    services::master_data::check_decimal,
};

const DOC: QualityDoc = QualityDoc::ItemSpec;
const MAX_CRITERIA: usize = 100;

pub const TOO_MANY_CRITERIA: &str = "Tiêu chuẩn tối đa 100 chỉ tiêu";

fn limit(label: &str, line: usize, value: Option<Decimal>) -> Result<Option<Decimal>, AppError> {
    let message = format!(
        "{label} {line}: giới hạn phải từ 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân"
    );
    value
        .map(|v| check_decimal(v, VALUE_LIMIT, &message))
        .transpose()
}

pub(super) fn criterion(
    label: &str,
    line: usize,
    req: CriterionRequest,
) -> Result<Criterion, AppError> {
    let invalid = |m: &str| AppError::Validation(format!("{label} {line}: {m}"));
    let name = text(Some(req.name)).ok_or_else(|| invalid("chưa có tên"))?;
    let (min_value, max_value, unit, expected) = match req.kind {
        CriterionKind::Numeric => {
            let (min, max) = (
                limit(label, line, req.min_value)?,
                limit(label, line, req.max_value)?,
            );
            match (min, max) {
                (None, None) => return Err(invalid("nhập giới hạn dưới hoặc giới hạn trên")),
                (Some(a), Some(b)) if a > b => {
                    return Err(invalid("giới hạn dưới lớn hơn giới hạn trên"));
                }
                _ => {}
            }
            (min, max, text(req.unit), None)
        }
        CriterionKind::Qualitative => {
            let expected =
                text(req.expected).ok_or_else(|| invalid("nhập yêu cầu (vd: không màu, trong)"))?;
            (None, None, None, Some(expected))
        }
    };
    Ok(Criterion {
        name,
        method: text(req.method),
        kind: req.kind,
        min_value,
        max_value,
        unit,
        expected,
    })
}

fn content(
    sampling: Option<String>,
    notes: Option<String>,
    criteria: Vec<CriterionRequest>,
) -> Result<SpecContent, AppError> {
    if criteria.len() > MAX_CRITERIA {
        return Err(AppError::Validation(TOO_MANY_CRITERIA.into()));
    }
    Ok(SpecContent {
        sampling: text(sampling),
        notes: text(notes),
        criteria: (1..)
            .zip(criteria)
            .map(|(line, c)| criterion("Chỉ tiêu", line, c))
            .collect::<Result<_, _>>()?,
    })
}

fn done(
    written: Result<Refusable<SpecDetail>, RepoError>,
    actor: &Actor,
    what: &'static str,
) -> Result<SpecDetailResponse, AppError> {
    let detail = unwrap(DOC, written?)?;
    tracing::info!(
        actor = %actor.audit_id(), spec_id = %detail.spec.id, item = %detail.spec.item.code,
        version = detail.spec.version, "{what}"
    );
    Ok(detail.into())
}

pub struct SpecService<R: SpecRepo> {
    repo: R,
}

impl<R: SpecRepo> SpecService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<ItemView>,
        query: SpecListQuery,
    ) -> Result<Page<SpecResponse>, AppError> {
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
        _granted: Granted<ItemView>,
        id: Uuid,
    ) -> Result<SpecDetailResponse, AppError> {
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
        req: CreateSpecRequest,
    ) -> Result<SpecDetailResponse, AppError> {
        let user = require_user(actor)?;
        let content = content(req.sampling, req.notes, req.criteria)?;
        done(
            self.repo.create(req.item_id, content, user).await,
            actor,
            "đã tạo tiêu chuẩn",
        )
    }

    pub async fn copy(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<SpecDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.copy(id, user).await,
            actor,
            "đã chép tiêu chuẩn sang phiên bản mới",
        )
    }

    pub async fn update(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: UpdateSpecRequest,
    ) -> Result<SpecDetailResponse, AppError> {
        let user = require_user(actor)?;
        let content = content(req.sampling, req.notes, req.criteria)?;
        done(
            self.repo.update(id, req.revision, content, user).await,
            actor,
            "đã sửa tiêu chuẩn",
        )
    }

    pub async fn delete(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        let user = require_user(actor)?;
        unwrap(DOC, self.repo.delete(id, user).await?)?;
        tracing::info!(actor = %actor.audit_id(), spec_id = %id, "đã xoá tiêu chuẩn nháp");
        Ok(())
    }

    pub async fn submit(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<SpecDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.submit(id, user).await,
            actor,
            "đã gửi duyệt tiêu chuẩn",
        )
    }

    pub async fn approve(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: RevisionRequest,
    ) -> Result<SpecDetailResponse, AppError> {
        let user = require_user(actor)?;
        done(
            self.repo.approve(id, req.revision, user).await,
            actor,
            "đã duyệt tiêu chuẩn",
        )
    }

    pub async fn reject(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<SpecDetailResponse, AppError> {
        let user = require_user(actor)?;
        let reason = require_reason(&req)?;
        done(
            self.repo.reject(id, reason, user).await,
            actor,
            "đã trả lại tiêu chuẩn",
        )
    }

    pub async fn obsolete(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<SpecDetailResponse, AppError> {
        let user = require_user(actor)?;
        let reason = require_reason(&req)?;
        done(
            self.repo.obsolete(id, reason, user).await,
            actor,
            "đã ngưng tiêu chuẩn",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(kind: CriterionKind) -> CriterionRequest {
        CriterionRequest {
            name: " pH ".into(),
            method: Some(" ".into()),
            kind,
            min_value: None,
            max_value: None,
            unit: None,
            expected: None,
        }
    }

    fn message(r: CriterionRequest) -> String {
        match criterion("Chỉ tiêu", 2, r) {
            Err(AppError::Validation(m)) => m,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn numeric_criteria_need_a_sensible_range() {
        assert_eq!(
            message(req(CriterionKind::Numeric)),
            "Chỉ tiêu 2: nhập giới hạn dưới hoặc giới hạn trên"
        );
        assert_eq!(
            message(CriterionRequest {
                min_value: Some(Decimal::from(7)),
                max_value: Some(Decimal::from(5)),
                ..req(CriterionKind::Numeric)
            }),
            "Chỉ tiêu 2: giới hạn dưới lớn hơn giới hạn trên"
        );
        let ok = criterion(
            "Chỉ tiêu",
            1,
            CriterionRequest {
                max_value: Some(Decimal::from(5)),
                expected: Some("bỏ qua".into()),
                ..req(CriterionKind::Numeric)
            },
        )
        .unwrap();
        assert_eq!(ok.name, "pH");
        assert_eq!(ok.method, None);
        assert_eq!(ok.expected, None);
    }

    #[test]
    fn qualitative_criteria_need_an_expected_result() {
        assert!(message(req(CriterionKind::Qualitative)).contains("nhập yêu cầu"));
        let ok = criterion(
            "Chỉ tiêu",
            1,
            CriterionRequest {
                expected: Some("Không màu".into()),
                min_value: Some(Decimal::ONE),
                ..req(CriterionKind::Qualitative)
            },
        )
        .unwrap();
        assert_eq!(ok.min_value, None);
    }
}
