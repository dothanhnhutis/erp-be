use application::dto::user::{ActivateAccountRequest, ActivationInfoRequest};
use axum::{Json, extract::State, response::IntoResponse};
use serde_json::json;

use crate::{errors::ApiError, extractors::validate::ValidatedBodyJson, state::AppState};

pub async fn activate_check_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<ActivationInfoRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.activation_service.inspect(body).await?))
}

pub async fn activate_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<ActivateAccountRequest>,
) -> Result<impl IntoResponse, ApiError> {
    state.activation_service.activate(body).await?;
    Ok(Json(
        json!({ "message": "Kích hoạt tài khoản thành công, vui lòng đăng nhập" }),
    ))
}
