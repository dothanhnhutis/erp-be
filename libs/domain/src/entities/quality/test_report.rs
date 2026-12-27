use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{Signature, code_enum, spec::Criterion};
use crate::entities::{
    document_event::DocumentEventRecord,
    item::ItemRef,
    purchase_order::UserRef,
    quality::spec::CriterionKind,
    stock::{LotStatus, ReevaluationResult},
};

code_enum!(TestReportStatus {
    Draft => "DRAFT",
    Submitted => "SUBMITTED",
    Approved => "APPROVED",
    Cancelled => "CANCELLED",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportLot {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestReportRecord {
    pub id: Uuid,
    pub report_number: String,
    pub lot: ReportLot,
    pub item: ItemRef,
    pub spec_id: Uuid,
    pub spec_version: i32,
    pub revision: i32,
    pub status: TestReportStatus,
    pub result: Option<ReevaluationResult>,
    pub sampled_on: Option<NaiveDate>,
    pub sampled_by: Option<String>,
    pub sample_qty: Option<String>,
    pub tested_on: Option<NaiveDate>,
    pub lab_name: Option<String>,
    pub lab_report_no: Option<String>,
    pub notes: Option<String>,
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
pub struct TestResultLine {
    pub line_no: i32,
    pub criterion: Criterion,
    pub value: Option<Decimal>,
    pub observed: Option<String>,
    pub passed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestReportDetail {
    pub report: TestReportRecord,
    pub sampling: Option<String>,
    pub results: Vec<TestResultLine>,
    pub events: Vec<DocumentEventRecord>,
}

pub fn judge(
    criterion: &Criterion,
    value: Option<Decimal>,
    claimed: Option<bool>,
) -> (Option<Decimal>, Option<bool>) {
    match criterion.kind {
        CriterionKind::Numeric => (value, value.map(|v| criterion.accepts(v))),
        CriterionKind::Qualitative => (None, claimed),
    }
}

pub fn conclude(passed: &[Option<bool>]) -> Option<ReevaluationResult> {
    if passed.is_empty() || passed.iter().any(Option::is_none) {
        return None;
    }
    Some(if passed.iter().all(|p| *p == Some(true)) {
        ReevaluationResult::Pass
    } else {
        ReevaluationResult::Fail
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conclusion_needs_every_criterion_and_one_failure_fails_the_lot() {
        assert_eq!(conclude(&[]), None);
        assert_eq!(conclude(&[Some(true), None]), None);
        assert_eq!(
            conclude(&[Some(true), Some(true)]),
            Some(ReevaluationResult::Pass)
        );
        assert_eq!(
            conclude(&[Some(true), Some(false)]),
            Some(ReevaluationResult::Fail)
        );
    }

    #[test]
    fn numeric_results_ignore_what_the_tester_claims() {
        let ph = Criterion {
            name: "pH".into(),
            method: None,
            kind: CriterionKind::Numeric,
            min_value: Some(Decimal::from(5)),
            max_value: Some(Decimal::from(7)),
            unit: None,
            expected: None,
        };
        let eight = Some(Decimal::from(8));
        assert_eq!(judge(&ph, eight, Some(true)), (eight, Some(false)));
        assert_eq!(judge(&ph, None, Some(true)), (None, None));
        let colour = Criterion {
            kind: CriterionKind::Qualitative,
            expected: Some("Không màu".into()),
            min_value: None,
            max_value: None,
            ..ph
        };
        assert_eq!(judge(&colour, eight, Some(true)), (None, Some(true)));
    }
}
