use std::marker::PhantomData;

use domain::{
    entities::quality::case::{CaseDetail, QualityCase},
    pagination::PageRequest,
    permissions::{LotQc, StockView},
    repositories::{
        RepoError,
        quality::{Refusable, case::CaseRepo},
    },
};
use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;
use validator::Validate;

use super::{doc_name, may_write, not_found, require_reason, require_user, text, unwrap};
use crate::{
    authz::{Actor, FORBIDDEN_MESSAGE, Granted},
    dto::{
        pagination::Page,
        production::ReasonRequest,
        quality::{
            RevisionRequest,
            case::{CaseDetailResponse, CaseResponse, UpdateCaseRequest},
        },
    },
    errors::AppError,
};

pub trait CaseSpec: QualityCase {
    type Query: DeserializeOwned + Validate + Send;
    type Request: DeserializeOwned + Validate + Send;
    type Response: From<Self::Body> + Serialize + Send;

    fn filter(query: Self::Query) -> (Self::Filter, PageRequest);
    fn content(req: Self::Request) -> Result<Self::Content, AppError>;
}

pub(super) fn needed(value: String, label: &str) -> Result<String, AppError> {
    text(Some(value)).ok_or_else(|| AppError::Validation(format!("Vui lòng nhập {label}")))
}

pub(super) fn cell(
    place: &str,
    label: &str,
    value: Option<String>,
    max: usize,
) -> Result<Option<String>, AppError> {
    match text(value) {
        Some(v) if v.chars().count() > max => Err(AppError::Validation(format!(
            "{place}: {label} tối đa {max} ký tự"
        ))),
        v => Ok(v),
    }
}

pub(super) fn row_cell(
    place: &str,
    label: &str,
    value: String,
    max: usize,
) -> Result<String, AppError> {
    cell(place, label, Some(value), max)?
        .ok_or_else(|| AppError::Validation(format!("{place}: chưa nhập {label}")))
}

pub struct CaseService<C, R> {
    repo: R,
    kind: PhantomData<C>,
}

type Detail<C> = CaseDetailResponse<<C as CaseSpec>::Response>;

impl<C: CaseSpec, R: CaseRepo<C>> CaseService<C, R> {
    pub fn new(repo: R) -> Self {
        Self {
            repo,
            kind: PhantomData,
        }
    }

    fn writer(actor: &Actor) -> Result<Uuid, AppError> {
        if !may_write(actor, C::DOC) {
            return Err(AppError::Forbidden(FORBIDDEN_MESSAGE.into()));
        }
        require_user(actor)
    }

    fn done(
        written: Result<Refusable<CaseDetail<C::Body>>, RepoError>,
        actor: &Actor,
        what: &'static str,
    ) -> Result<Detail<C>, AppError> {
        let detail = unwrap(C::DOC, written?)?;
        tracing::info!(
            actor = %actor.audit_id(), number = %detail.case.header.doc_number,
            "{what} {}", doc_name(C::DOC)
        );
        Ok(CaseDetailResponse::from_detail(detail))
    }

    pub async fn list(
        &self,
        _granted: Granted<StockView>,
        query: C::Query,
    ) -> Result<Page<CaseResponse<C::Response>>, AppError> {
        let (filter, page) = C::filter(query);
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged
                .items
                .into_iter()
                .map(CaseResponse::from_case)
                .collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(&self, _granted: Granted<StockView>, id: Uuid) -> Result<Detail<C>, AppError> {
        self.repo
            .find(id)
            .await?
            .map(CaseDetailResponse::from_detail)
            .ok_or_else(|| not_found(C::DOC))
    }

    pub async fn create(&self, actor: &Actor, req: C::Request) -> Result<Detail<C>, AppError> {
        let user = Self::writer(actor)?;
        let content = C::content(req)?;
        Self::done(self.repo.create(content, user).await, actor, "đã lập")
    }

    pub async fn update(
        &self,
        actor: &Actor,
        id: Uuid,
        req: UpdateCaseRequest<C::Request>,
    ) -> Result<Detail<C>, AppError> {
        let user = Self::writer(actor)?;
        let content = C::content(req.content)?;
        Self::done(
            self.repo.update(id, req.revision, content, user).await,
            actor,
            "đã sửa",
        )
    }

    pub async fn submit(&self, actor: &Actor, id: Uuid) -> Result<Detail<C>, AppError> {
        let user = Self::writer(actor)?;
        Self::done(self.repo.submit(id, user).await, actor, "đã gửi duyệt")
    }

    pub async fn approve(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: RevisionRequest,
    ) -> Result<Detail<C>, AppError> {
        let user = require_user(actor)?;
        Self::done(
            self.repo.approve(id, req.revision, user).await,
            actor,
            "đã duyệt",
        )
    }

    pub async fn reject(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<Detail<C>, AppError> {
        let user = require_user(actor)?;
        let reason = require_reason(&req)?;
        Self::done(
            self.repo.reject(id, reason, user).await,
            actor,
            "đã trả lại",
        )
    }

    pub async fn cancel(
        &self,
        _granted: Granted<LotQc>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<Detail<C>, AppError> {
        let user = require_user(actor)?;
        let reason = require_reason(&req)?;
        Self::done(self.repo.cancel(id, reason, user).await, actor, "đã huỷ")
    }
}
