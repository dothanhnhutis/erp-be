use chrono::NaiveDate;
use uuid::Uuid;

use super::{
    DocStatus, QualityDoc,
    case::{QualityCase, Severity, required},
    code_enum,
    test_report::ReportLot,
};

code_enum!(DeviationArea {
    Receiving => "RECEIVING",
    Storage => "STORAGE",
    Production => "PRODUCTION",
    Testing => "TESTING",
    Equipment => "EQUIPMENT",
    Other => "OTHER",
});

code_enum!(Disposition {
    Accept => "ACCEPT",
    Rework => "REWORK",
    Reject => "REJECT",
    NotApplicable => "NOT_APPLICABLE",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviationOrder {
    pub id: Uuid,
    pub order_number: String,
    pub batch_no: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviationText {
    pub area: DeviationArea,
    pub severity: Severity,
    pub title: String,
    pub occurred_on: NaiveDate,
    pub description: String,
    pub containment: Option<String>,
    pub impact: Option<String>,
    pub root_cause: Option<String>,
    pub corrective_action: Option<String>,
    pub preventive_action: Option<String>,
    pub disposition: Option<Disposition>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviationContent {
    pub text: DeviationText,
    pub order_id: Option<Uuid>,
    pub lot_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deviation {
    pub text: DeviationText,
    pub order: Option<DeviationOrder>,
    pub lots: Vec<ReportLot>,
}

#[derive(Debug, Clone, Default)]
pub struct DeviationFilter {
    pub q: Option<String>,
    pub status: Option<DocStatus>,
    pub severity: Option<Severity>,
    pub lot_id: Option<Uuid>,
    pub order_id: Option<Uuid>,
}

pub struct Deviations;

impl QualityCase for Deviations {
    const DOC: QualityDoc = QualityDoc::Deviation;
    type Content = DeviationContent;
    type Filter = DeviationFilter;
    type Body = Deviation;

    fn missing(body: &Deviation) -> Vec<&'static str> {
        let t = &body.text;
        required([
            (t.impact.is_some(), "đánh giá ảnh hưởng"),
            (t.root_cause.is_some(), "nguyên nhân"),
            (t.corrective_action.is_some(), "hành động khắc phục"),
            (t.disposition.is_some(), "kết luận xử lý"),
        ])
    }
}
