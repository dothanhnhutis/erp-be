use chrono::{DateTime, NaiveDate, Utc};
use uuid::Uuid;

use super::{
    DocStatus, QualityDoc,
    case::{QualityCase, required},
    code_enum,
};

code_enum!(DocumentCategory {
    Sop => "SOP",
    Instruction => "INSTRUCTION",
    Form => "FORM",
    Policy => "POLICY",
    Other => "OTHER",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlledDocumentContent {
    pub code: String,
    pub category: DocumentCategory,
    pub title: String,
    pub owner: Option<String>,
    pub change_summary: Option<String>,
    pub effective_on: Option<NaiveDate>,
    pub review_on: Option<NaiveDate>,
    pub training_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlledDocument {
    pub content: ControlledDocumentContent,
    pub version: i32,
    pub superseded_at: Option<DateTime<Utc>>,
    pub file_count: i64,
    pub training_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentRef {
    pub id: Uuid,
    pub code: String,
    pub version: i32,
    pub title: String,
}

#[derive(Debug, Clone, Default)]
pub struct ControlledDocumentFilter {
    pub q: Option<String>,
    pub status: Option<DocStatus>,
    pub category: Option<DocumentCategory>,
    pub current: Option<bool>,
}

pub struct ControlledDocuments;

impl QualityCase for ControlledDocuments {
    const DOC: QualityDoc = QualityDoc::ControlledDocument;
    type Content = ControlledDocumentContent;
    type Filter = ControlledDocumentFilter;
    type Body = ControlledDocument;

    fn missing(body: &ControlledDocument) -> Vec<&'static str> {
        required([
            (body.content.change_summary.is_some(), "nội dung thay đổi"),
            (body.content.effective_on.is_some(), "ngày hiệu lực"),
            (body.file_count > 0, "file tài liệu đính kèm"),
        ])
    }
}
