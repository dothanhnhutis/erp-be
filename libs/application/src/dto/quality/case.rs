use chrono::{DateTime, Utc};
use domain::entities::quality::{
    DocStatus,
    case::{Case, CaseDetail, CaseHeader, CodeRef},
    test_report::ReportLot,
};
use domain::entities::stock::LotStatus;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::{Validate, ValidationErrors};

use super::SignatureResponse;
use crate::dto::{
    auth::serialize_dt_to_3millis, document_event::DocumentEventResponse,
    purchasing::UserRefResponse,
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCaseRequest<T> {
    pub revision: i32,
    pub content: T,
}

impl<T: Validate> Validate for UpdateCaseRequest<T> {
    fn validate(&self) -> Result<(), ValidationErrors> {
        self.content.validate()
    }
}

#[derive(Debug, Serialize)]
pub struct CodeRefResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
}

impl From<CodeRef> for CodeRefResponse {
    fn from(r: CodeRef) -> Self {
        Self {
            id: r.id,
            code: r.code,
            name: r.name,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CaseLotResponse {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
}

impl From<ReportLot> for CaseLotResponse {
    fn from(l: ReportLot) -> Self {
        Self {
            id: l.id,
            lot_code: l.lot_code,
            status: l.status,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CaseHeaderResponse {
    pub id: Uuid,
    pub doc_number: String,
    pub revision: i32,
    pub status: DocStatus,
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

impl From<CaseHeader> for CaseHeaderResponse {
    fn from(h: CaseHeader) -> Self {
        Self {
            id: h.id,
            doc_number: h.doc_number,
            revision: h.revision,
            status: h.status,
            review_notes: h.review_notes,
            cancel_reason: h.cancel_reason,
            created_by: h.created_by.into(),
            submitted: h.submitted.map(Into::into),
            approved: h.approved.map(Into::into),
            cancelled: h.cancelled.map(Into::into),
            created_at: h.created_at,
            updated_at: h.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CaseResponse<B> {
    #[serde(flatten)]
    pub header: CaseHeaderResponse,
    #[serde(flatten)]
    pub body: B,
}

impl<B> CaseResponse<B> {
    pub fn from_case<T: Into<B>>(case: Case<T>) -> Self {
        Self {
            header: case.header.into(),
            body: case.body.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CaseDetailResponse<B> {
    #[serde(flatten)]
    pub case: CaseResponse<B>,
    pub events: Vec<DocumentEventResponse>,
}

impl<B> CaseDetailResponse<B> {
    pub fn from_detail<T: Into<B>>(detail: CaseDetail<T>) -> Self {
        Self {
            case: CaseResponse::from_case(detail.case),
            events: detail.events.into_iter().map(Into::into).collect(),
        }
    }
}
