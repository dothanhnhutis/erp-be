use chrono::NaiveDate;
use domain::{
    entities::quality::training::{
        Attendee, TrainingContent, TrainingFilter, TrainingText, Trainings,
    },
    pagination::PageRequest,
};

use super::{
    case::{CaseSpec, cell, needed, row_cell},
    text,
};
use crate::{
    dto::quality::training::{TrainingListQuery, TrainingRequest, TrainingResponse},
    errors::AppError,
    services::stock::today_vn,
};

pub const HELD_IN_FUTURE: &str = "Ngày đào tạo không được sau hôm nay";

fn attendee(line: usize, a: Attendee) -> Result<Attendee, AppError> {
    let place = format!("Người dự dòng {line}");
    Ok(Attendee {
        name: row_cell(&place, "tên", a.name, 255)?,
        department: cell(&place, "bộ phận", a.department, 255)?,
        passed: a.passed,
        notes: cell(&place, "ghi chú", a.notes, 500)?,
    })
}

fn content(req: TrainingRequest, today: NaiveDate) -> Result<TrainingContent, AppError> {
    if req.held_on > today {
        return Err(AppError::Validation(HELD_IN_FUTURE.into()));
    }
    Ok(TrainingContent {
        text: TrainingText {
            title: needed(req.title, "chủ đề")?,
            held_on: req.held_on,
            trainer: text(req.trainer),
            content: text(req.content),
            assessment: text(req.assessment),
            attendees: (1..)
                .zip(req.attendees)
                .map(|(line, a)| attendee(line, a))
                .collect::<Result<_, _>>()?,
        },
        document_id: req.document_id,
    })
}

impl CaseSpec for Trainings {
    type Query = TrainingListQuery;
    type Request = TrainingRequest;
    type Response = TrainingResponse;

    fn filter(query: TrainingListQuery) -> (TrainingFilter, PageRequest) {
        query.into_filter()
    }

    fn content(req: TrainingRequest) -> Result<TrainingContent, AppError> {
        content(req, today_vn())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attendees_need_a_name_and_the_day_must_be_past() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let person = |name: &str| Attendee {
            name: name.into(),
            department: Some(" ".into()),
            passed: Some(true),
            notes: None,
        };
        let req = TrainingRequest {
            title: "Vệ sinh tay".into(),
            held_on: today,
            trainer: None,
            document_id: None,
            content: None,
            assessment: None,
            attendees: vec![person(" An ")],
        };
        let ok = content(req.clone(), today).unwrap();
        assert_eq!(ok.text.attendees[0].name, "An");
        assert_eq!(ok.text.attendees[0].department, None);
        assert!(content(req.clone(), today.pred_opt().unwrap()).is_err());
        let blank = TrainingRequest {
            attendees: vec![person("An"), person(" ")],
            ..req
        };
        let Err(AppError::Validation(message)) = content(blank, today) else {
            panic!("nhận người dự không tên");
        };
        assert_eq!(message, "Người dự dòng 2: chưa nhập tên");
    }
}
