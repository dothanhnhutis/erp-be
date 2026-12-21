use domain::{
    entities::{delivery::ConfirmOutcome, stock::StockDocStatus, stock_issue::IssueType},
    permissions::StockIssueView,
    repositories::delivery::DeliveryRepo,
};
use shared::config::CompanyConfig;
use uuid::Uuid;

use crate::{
    authz::Granted,
    dto::{
        customer_receipt::CompanyResponse,
        delivery::{
            ConfirmDeliveryRequest, DeliveryNoteResponse, PublicDeliveryResponse, is_token,
        },
    },
    errors::AppError,
};

pub const DELIVERY_NOT_FOUND: &str = "Không tìm thấy phiếu giao hàng";
pub const DELIVERY_ONLY_POSTED_SALE: &str = "Chỉ in phiếu giao hàng cho phiếu xuất bán đã ghi sổ";
pub const DELIVERY_ALREADY_CONFIRMED: &str = "Phiếu giao hàng này đã được xác nhận";
pub const DELIVERY_CANCELLED: &str = "Phiếu xuất kho đã bị huỷ, không thể xác nhận";

pub struct DeliveryService<R: DeliveryRepo> {
    repo: R,
    company: CompanyResponse,
    web_app_url: Option<String>,
}

impl<R: DeliveryRepo> DeliveryService<R> {
    pub fn new(repo: R, company: &CompanyConfig, web_app_url: Option<String>) -> Self {
        Self {
            repo,
            company: company.into(),
            web_app_url,
        }
    }

    pub async fn note(
        &self,
        _granted: Granted<StockIssueView>,
        issue_id: Uuid,
    ) -> Result<DeliveryNoteResponse, AppError> {
        let note = self
            .repo
            .note(issue_id)
            .await?
            .ok_or_else(|| AppError::NotFound(super::issue::ISSUE_NOT_FOUND.into()))?;
        if note.issue_type != IssueType::Sale || note.status != StockDocStatus::Posted {
            return Err(AppError::Validation(DELIVERY_ONLY_POSTED_SALE.into()));
        }
        Ok(DeliveryNoteResponse::new(
            self.company.clone(),
            note,
            self.web_app_url.as_deref(),
        ))
    }

    pub async fn public(&self, token: &str) -> Result<PublicDeliveryResponse, AppError> {
        if !is_token(token) {
            return Err(AppError::NotFound(DELIVERY_NOT_FOUND.into()));
        }
        let note = self
            .repo
            .by_token(token)
            .await?
            .ok_or_else(|| AppError::NotFound(DELIVERY_NOT_FOUND.into()))?;
        Ok(PublicDeliveryResponse::new(&self.company, note))
    }

    pub async fn confirm(
        &self,
        token: &str,
        req: ConfirmDeliveryRequest,
        client_ip: Option<String>,
        user_agent: Option<String>,
    ) -> Result<PublicDeliveryResponse, AppError> {
        if !is_token(token) {
            return Err(AppError::NotFound(DELIVERY_NOT_FOUND.into()));
        }
        match self
            .repo
            .confirm(token, req.into_receipt(client_ip, user_agent))
            .await?
        {
            ConfirmOutcome::Done(note) => Ok(PublicDeliveryResponse::new(&self.company, *note)),
            ConfirmOutcome::NotFound => Err(AppError::NotFound(DELIVERY_NOT_FOUND.into())),
            ConfirmOutcome::AlreadyConfirmed => {
                Err(AppError::Conflict(DELIVERY_ALREADY_CONFIRMED.into()))
            }
            ConfirmOutcome::Cancelled => Err(AppError::Conflict(DELIVERY_CANCELLED.into())),
        }
    }
}
