use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::{
    DocStatus, QualityDoc,
    case::{QualityCase, Severity, required},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub description: String,
    pub severity: Severity,
    pub action: Option<String>,
    pub responsible: Option<String>,
    pub due_on: Option<NaiveDate>,
    pub done_on: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalAudit {
    pub title: String,
    pub scope: String,
    pub planned_on: NaiveDate,
    pub held_on: Option<NaiveDate>,
    pub auditors: Option<String>,
    pub findings: Vec<Finding>,
    pub conclusion: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct InternalAuditFilter {
    pub q: Option<String>,
    pub status: Option<DocStatus>,
}

pub struct InternalAudits;

impl QualityCase for InternalAudits {
    const DOC: QualityDoc = QualityDoc::InternalAudit;
    type Content = InternalAudit;
    type Filter = InternalAuditFilter;
    type Body = InternalAudit;

    fn missing(body: &InternalAudit) -> Vec<&'static str> {
        let fixed =
            |f: &Finding| f.action.is_some() && f.responsible.is_some() && f.done_on.is_some();
        required([
            (body.held_on.is_some(), "ngày kiểm tra"),
            (body.auditors.is_some(), "người kiểm tra"),
            (body.conclusion.is_some(), "kết luận"),
            (
                body.findings.iter().all(fixed),
                "cách khắc phục, người phụ trách và ngày xong của từng điểm phát hiện",
            ),
        ])
    }
}
