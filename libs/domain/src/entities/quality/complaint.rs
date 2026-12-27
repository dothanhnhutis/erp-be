use chrono::NaiveDate;
use uuid::Uuid;

use super::{
    DocStatus, QualityDoc,
    case::{CodeRef, QualityCase, Severity, required},
    test_report::ReportLot,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplaintText {
    pub severity: Severity,
    pub title: String,
    pub received_on: NaiveDate,
    pub contact: Option<String>,
    pub qty_text: Option<String>,
    pub description: String,
    pub investigation: Option<String>,
    pub justified: Option<bool>,
    pub root_cause: Option<String>,
    pub corrective_action: Option<String>,
    pub recall_needed: Option<bool>,
    pub reply: Option<String>,
    pub replied_on: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplaintContent {
    pub text: ComplaintText,
    pub customer_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Complaint {
    pub text: ComplaintText,
    pub customer: Option<CodeRef>,
    pub item: Option<CodeRef>,
    pub lot: Option<ReportLot>,
}

#[derive(Debug, Clone, Default)]
pub struct ComplaintFilter {
    pub q: Option<String>,
    pub status: Option<DocStatus>,
    pub severity: Option<Severity>,
    pub customer_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
}

pub struct Complaints;

impl QualityCase for Complaints {
    const DOC: QualityDoc = QualityDoc::Complaint;
    type Content = ComplaintContent;
    type Filter = ComplaintFilter;
    type Body = Complaint;

    fn missing(body: &Complaint) -> Vec<&'static str> {
        let t = &body.text;
        required([
            (t.investigation.is_some(), "kết quả điều tra"),
            (t.justified.is_some(), "khiếu nại đúng hay không"),
            (t.corrective_action.is_some(), "cách xử lý"),
            (t.recall_needed.is_some(), "có cần thu hồi hay không"),
            (t.reply.is_some(), "nội dung trả lời khách"),
            (t.replied_on.is_some(), "ngày trả lời khách"),
        ])
    }
}
