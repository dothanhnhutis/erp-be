use std::collections::BTreeSet;

use chrono::NaiveDate;
use domain::{
    entities::quality::deviation::{DeviationContent, DeviationFilter, DeviationText, Deviations},
    pagination::PageRequest,
};

use super::{
    case::{CaseSpec, needed},
    text,
};
use crate::{
    dto::quality::deviation::{DeviationListQuery, DeviationRequest, DeviationResponse},
    errors::AppError,
    services::stock::today_vn,
};

pub const OCCURRED_IN_FUTURE: &str = "Ngày xảy ra không được sau hôm nay";

fn content(req: DeviationRequest, today: NaiveDate) -> Result<DeviationContent, AppError> {
    if req.occurred_on > today {
        return Err(AppError::Validation(OCCURRED_IN_FUTURE.into()));
    }
    Ok(DeviationContent {
        text: DeviationText {
            area: req.area,
            severity: req.severity,
            title: needed(req.title, "tóm tắt sai lệch")?,
            occurred_on: req.occurred_on,
            description: needed(req.description, "mô tả sự việc")?,
            containment: text(req.containment),
            impact: text(req.impact),
            root_cause: text(req.root_cause),
            corrective_action: text(req.corrective_action),
            preventive_action: text(req.preventive_action),
            disposition: req.disposition,
        },
        order_id: req.order_id,
        lot_ids: req
            .lot_ids
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    })
}

impl CaseSpec for Deviations {
    type Query = DeviationListQuery;
    type Request = DeviationRequest;
    type Response = DeviationResponse;

    fn filter(query: DeviationListQuery) -> (DeviationFilter, PageRequest) {
        query.into_filter()
    }

    fn content(req: DeviationRequest) -> Result<DeviationContent, AppError> {
        content(req, today_vn())
    }
}

#[cfg(test)]
mod tests {
    use domain::entities::quality::{case::Severity, deviation::DeviationArea};
    use uuid::Uuid;

    use super::*;

    #[test]
    fn contents_are_trimmed_and_lots_counted_once() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let req = DeviationRequest {
            area: DeviationArea::Storage,
            severity: Severity::Minor,
            title: " Bao rách ".into(),
            occurred_on: today,
            description: "Rách khi hạ hàng".into(),
            order_id: None,
            lot_ids: vec![Uuid::nil(), Uuid::nil()],
            containment: Some("  ".into()),
            impact: None,
            root_cause: None,
            corrective_action: None,
            preventive_action: None,
            disposition: None,
        };
        let ok = content(req.clone(), today).unwrap();
        assert_eq!(ok.text.title, "Bao rách");
        assert_eq!(ok.text.containment, None);
        assert_eq!(ok.lot_ids, vec![Uuid::nil()]);
        assert!(content(req.clone(), today.pred_opt().unwrap()).is_err());
        let blank = DeviationRequest {
            description: "  ".into(),
            ..req
        };
        assert!(content(blank, today).is_err());
    }
}
