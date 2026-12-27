use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::{DocStatus, QualityDoc, Signature, code_enum};
use crate::entities::{document_event::DocumentEventRecord, purchase_order::UserRef};

code_enum!(Severity {
    Minor => "MINOR",
    Major => "MAJOR",
    Critical => "CRITICAL",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseHeader {
    pub id: Uuid,
    pub doc_number: String,
    pub revision: i32,
    pub status: DocStatus,
    pub review_notes: Option<String>,
    pub cancel_reason: Option<String>,
    pub created_by: UserRef,
    pub submitted: Option<Signature>,
    pub approved: Option<Signature>,
    pub cancelled: Option<Signature>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case<B> {
    pub header: CaseHeader,
    pub body: B,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseDetail<B> {
    pub case: Case<B>,
    pub events: Vec<DocumentEventRecord>,
}

pub trait QualityCase: Send + Sync + 'static {
    const DOC: QualityDoc;
    type Content: Send + Sync;
    type Filter: Send + Sync;
    type Body: Send + Sync;

    fn missing(body: &Self::Body) -> Vec<&'static str>;
}

pub(super) fn required<const N: usize>(fields: [(bool, &'static str); N]) -> Vec<&'static str> {
    fields
        .into_iter()
        .filter(|(present, _)| !present)
        .map(|(_, name)| name)
        .collect()
}
