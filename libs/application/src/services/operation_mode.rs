use domain::{
    entities::operation_mode::OperationMode, permissions::OperationModeChange,
    repositories::operation_mode::OperationModeRepo,
};

use crate::{
    authz::{Actor, Granted},
    dto::operation_mode::{
        ChangeOperationModeRequest, OperationModeOverviewResponse, OperationModeResponse,
    },
    errors::AppError,
    services::master_data::normalize_optional_text,
};

pub const CHANGE_REASON_REQUIRED: &str = "Vui lòng ghi lý do đổi chế độ vận hành";
pub const CHANGE_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới đổi chế độ vận hành";

fn mode_label(mode: OperationMode) -> &'static str {
    match mode {
        OperationMode::Basic => "Cơ bản",
        OperationMode::Gmp => "GMP",
    }
}

pub struct OperationModeService<R: OperationModeRepo> {
    repo: R,
}

impl<R: OperationModeRepo> OperationModeService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn current(&self) -> Result<OperationModeResponse, AppError> {
        Ok(OperationModeResponse {
            mode: self.repo.current().await?,
        })
    }

    pub async fn overview(
        &self,
        _granted: Granted<OperationModeChange>,
    ) -> Result<OperationModeOverviewResponse, AppError> {
        Ok(OperationModeOverviewResponse {
            mode: self.repo.current().await?,
            readiness: self.repo.readiness().await?.into(),
            history: self
                .repo
                .history()
                .await?
                .into_iter()
                .map(Into::into)
                .collect(),
        })
    }

    pub async fn change(
        &self,
        _granted: Granted<OperationModeChange>,
        actor: &Actor,
        req: ChangeOperationModeRequest,
    ) -> Result<OperationModeResponse, AppError> {
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(CHANGE_USER_REQUIRED.into()))?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CHANGE_REASON_REQUIRED.into()))?;
        if !self.repo.change(req.mode, reason, user_id).await? {
            return Err(AppError::Conflict(format!(
                "Hệ thống đang ở chế độ {} rồi",
                mode_label(req.mode)
            )));
        }
        tracing::warn!(%user_id, mode = req.mode.as_str(), "đã đổi chế độ vận hành");
        Ok(OperationModeResponse { mode: req.mode })
    }
}
