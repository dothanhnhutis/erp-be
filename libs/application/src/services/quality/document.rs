use domain::{
    entities::quality::document::{
        ControlledDocumentContent, ControlledDocumentFilter, ControlledDocuments,
    },
    pagination::PageRequest,
};

use super::{
    case::{CaseSpec, needed},
    text,
};
use crate::{
    dto::quality::document::{
        ControlledDocumentListQuery, ControlledDocumentRequest, ControlledDocumentResponse,
    },
    errors::AppError,
    services::master_data::normalize_code,
};

const CODE_MAX_CHARS: usize = 50;

pub const REVIEW_BEFORE_EFFECTIVE: &str = "Ngày xem xét lại phải sau ngày hiệu lực";

impl CaseSpec for ControlledDocuments {
    type Query = ControlledDocumentListQuery;
    type Request = ControlledDocumentRequest;
    type Response = ControlledDocumentResponse;

    fn filter(query: ControlledDocumentListQuery) -> (ControlledDocumentFilter, PageRequest) {
        query.into_filter()
    }

    fn content(req: ControlledDocumentRequest) -> Result<ControlledDocumentContent, AppError> {
        if let (Some(from), Some(review)) = (req.effective_on, req.review_on)
            && review <= from
        {
            return Err(AppError::Validation(REVIEW_BEFORE_EFFECTIVE.into()));
        }
        Ok(ControlledDocumentContent {
            code: normalize_code(&req.code, CODE_MAX_CHARS)?,
            category: req.category,
            title: needed(req.title, "tên tài liệu")?,
            owner: text(req.owner),
            change_summary: text(req.change_summary),
            effective_on: req.effective_on,
            review_on: req.review_on,
            training_required: req.training_required,
        })
    }
}
