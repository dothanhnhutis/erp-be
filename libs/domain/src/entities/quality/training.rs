use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    DocStatus, QualityDoc,
    case::{QualityCase, required},
    document::DocumentRef,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attendee {
    pub name: String,
    pub department: Option<String>,
    pub passed: Option<bool>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrainingText {
    pub title: String,
    pub held_on: NaiveDate,
    pub trainer: Option<String>,
    pub content: Option<String>,
    pub assessment: Option<String>,
    pub attendees: Vec<Attendee>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrainingContent {
    pub text: TrainingText,
    pub document_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Training {
    pub text: TrainingText,
    pub document: Option<DocumentRef>,
}

#[derive(Debug, Clone, Default)]
pub struct TrainingFilter {
    pub q: Option<String>,
    pub status: Option<DocStatus>,
    pub document_id: Option<Uuid>,
}

pub struct Trainings;

impl QualityCase for Trainings {
    const DOC: QualityDoc = QualityDoc::Training;
    type Content = TrainingContent;
    type Filter = TrainingFilter;
    type Body = Training;

    fn missing(body: &Training) -> Vec<&'static str> {
        let t = &body.text;
        required([
            (t.trainer.is_some(), "người đào tạo"),
            (t.content.is_some(), "nội dung đào tạo"),
            (!t.attendees.is_empty(), "danh sách người dự"),
            (
                t.attendees.iter().all(|a| a.passed.is_some()),
                "kết quả của từng người dự",
            ),
        ])
    }
}
