use chrono::NaiveDate;
use domain::{
    entities::quality::complaint::{ComplaintContent, ComplaintFilter, ComplaintText, Complaints},
    pagination::PageRequest,
};

use super::{
    case::{CaseSpec, needed},
    text,
};
use crate::{
    dto::quality::complaint::{ComplaintListQuery, ComplaintRequest, ComplaintResponse},
    errors::AppError,
    services::stock::today_vn,
};

pub const DATE_IN_FUTURE: &str = "Ngày nhận và ngày trả lời khách không được sau hôm nay";
pub const REPLIED_BEFORE_RECEIVED: &str = "Ngày trả lời khách không được trước ngày nhận khiếu nại";
pub const COMPLAINANT_REQUIRED: &str = "Chọn khách hàng hoặc ghi người khiếu nại";

fn content(req: ComplaintRequest, today: NaiveDate) -> Result<ComplaintContent, AppError> {
    let refuse = |message: &str| Err(AppError::Validation(message.into()));
    if req.received_on > today || req.replied_on > Some(today) {
        return refuse(DATE_IN_FUTURE);
    }
    if req.replied_on.is_some_and(|d| d < req.received_on) {
        return refuse(REPLIED_BEFORE_RECEIVED);
    }
    let contact = text(req.contact);
    if req.customer_id.is_none() && contact.is_none() {
        return refuse(COMPLAINANT_REQUIRED);
    }
    Ok(ComplaintContent {
        text: ComplaintText {
            severity: req.severity,
            title: needed(req.title, "tóm tắt khiếu nại")?,
            received_on: req.received_on,
            contact,
            qty_text: text(req.qty_text),
            description: needed(req.description, "nội dung khiếu nại")?,
            investigation: text(req.investigation),
            justified: req.justified,
            root_cause: text(req.root_cause),
            corrective_action: text(req.corrective_action),
            recall_needed: req.recall_needed,
            reply: text(req.reply),
            replied_on: req.replied_on,
        },
        customer_id: req.customer_id,
        item_id: req.item_id,
        lot_id: req.lot_id,
    })
}

impl CaseSpec for Complaints {
    type Query = ComplaintListQuery;
    type Request = ComplaintRequest;
    type Response = ComplaintResponse;

    fn filter(query: ComplaintListQuery) -> (ComplaintFilter, PageRequest) {
        query.into_filter()
    }

    fn content(req: ComplaintRequest) -> Result<ComplaintContent, AppError> {
        content(req, today_vn())
    }
}

#[cfg(test)]
mod tests {
    use domain::entities::quality::case::Severity;

    use super::*;

    #[test]
    fn complaints_need_a_complainant_and_dates_in_order() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let req = ComplaintRequest {
            severity: Severity::Major,
            title: "Kem tách lớp".into(),
            received_on: day(20),
            customer_id: None,
            contact: Some("Chị Hoa".into()),
            item_id: None,
            lot_id: None,
            qty_text: None,
            description: "Mở nắp thấy tách nước".into(),
            investigation: None,
            justified: None,
            root_cause: None,
            corrective_action: None,
            recall_needed: None,
            reply: None,
            replied_on: None,
        };
        let message = |change: &dyn Fn(&mut ComplaintRequest)| {
            let mut changed = req.clone();
            change(&mut changed);
            match content(changed, day(28)) {
                Err(AppError::Validation(m)) => m,
                other => panic!("{other:?}"),
            }
        };
        assert!(content(req.clone(), day(28)).is_ok());
        assert_eq!(message(&|r| r.contact = None), COMPLAINANT_REQUIRED);
        assert_eq!(message(&|r| r.received_on = day(29)), DATE_IN_FUTURE);
        assert_eq!(message(&|r| r.replied_on = Some(day(29))), DATE_IN_FUTURE);
        assert_eq!(
            message(&|r| r.replied_on = Some(day(19))),
            REPLIED_BEFORE_RECEIVED
        );
    }
}
