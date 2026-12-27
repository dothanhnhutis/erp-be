use chrono::NaiveDate;
use domain::{
    entities::quality::internal_audit::{
        Finding, InternalAudit, InternalAuditFilter, InternalAudits,
    },
    pagination::PageRequest,
};

use super::{
    case::{CaseSpec, cell, needed, row_cell},
    text,
};
use crate::{
    dto::quality::internal_audit::{
        InternalAuditListQuery, InternalAuditRequest, InternalAuditResponse,
    },
    errors::AppError,
    services::stock::today_vn,
};

pub const DATE_IN_FUTURE: &str = "Ngày kiểm tra và ngày khắc phục xong không được sau hôm nay";

fn finding(line: usize, f: Finding) -> Result<Finding, AppError> {
    let place = format!("Điểm phát hiện {line}");
    Ok(Finding {
        description: row_cell(&place, "nội dung", f.description, 1000)?,
        severity: f.severity,
        action: cell(&place, "cách khắc phục", f.action, 1000)?,
        responsible: cell(&place, "người phụ trách", f.responsible, 255)?,
        due_on: f.due_on,
        done_on: f.done_on,
    })
}

fn content(req: InternalAuditRequest, today: NaiveDate) -> Result<InternalAudit, AppError> {
    let done = req.findings.iter().filter_map(|f| f.done_on);
    if done.chain(req.held_on).any(|d| d > today) {
        return Err(AppError::Validation(DATE_IN_FUTURE.into()));
    }
    Ok(InternalAudit {
        title: needed(req.title, "tên đợt")?,
        scope: needed(req.scope, "phạm vi")?,
        planned_on: req.planned_on,
        held_on: req.held_on,
        auditors: text(req.auditors),
        findings: (1..)
            .zip(req.findings)
            .map(|(line, f)| finding(line, f))
            .collect::<Result<_, _>>()?,
        conclusion: text(req.conclusion),
    })
}

impl CaseSpec for InternalAudits {
    type Query = InternalAuditListQuery;
    type Request = InternalAuditRequest;
    type Response = InternalAuditResponse;

    fn filter(query: InternalAuditListQuery) -> (InternalAuditFilter, PageRequest) {
        query.into_filter()
    }

    fn content(req: InternalAuditRequest) -> Result<InternalAudit, AppError> {
        content(req, today_vn())
    }
}

#[cfg(test)]
mod tests {
    use domain::entities::quality::case::Severity;

    use super::*;

    #[test]
    fn plans_may_be_ahead_but_work_done_may_not() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let req = |held_on, done_on| InternalAuditRequest {
            title: "Quý 4".into(),
            scope: "Kho".into(),
            planned_on: day(31),
            held_on,
            auditors: None,
            findings: vec![Finding {
                description: "Thiếu nhãn".into(),
                severity: Severity::Minor,
                action: None,
                responsible: None,
                due_on: Some(day(31)),
                done_on,
            }],
            conclusion: None,
        };
        assert!(content(req(None, None), day(28)).is_ok());
        assert!(content(req(Some(day(29)), None), day(28)).is_err());
        assert!(content(req(Some(day(28)), Some(day(29))), day(28)).is_err());
    }
}
