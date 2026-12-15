use application::dto::password_reset::{
    ForgotPasswordRequest, PasswordResetInfoRequest, ResetPasswordRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use serde_json::json;

use crate::{errors::ApiError, extractors::validate::ValidatedBodyJson, state::AppState};

const FORGOT_PASSWORD_ACCEPTED: &str =
    "Nếu email thuộc một tài khoản trong hệ thống, bạn sẽ nhận được hướng dẫn trong vài phút";

pub async fn forgot_password_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<ForgotPasswordRequest>,
) -> impl IntoResponse {
    let service = state.password_reset_service.clone();
    tokio::spawn(async move {
        if let Err(e) = service.request(&body.email).await {
            tracing::error!("quên mật khẩu: xử lý yêu cầu lỗi: {e}");
        }
    });
    (
        StatusCode::ACCEPTED,
        Json(json!({ "message": FORGOT_PASSWORD_ACCEPTED })),
    )
}

pub async fn reset_password_check_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<PasswordResetInfoRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.password_reset_service.inspect(body).await?))
}

pub async fn reset_password_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<ResetPasswordRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let done = state.password_reset_service.reset(body).await?;
    state
        .auth_service
        .evict_sessions(done.user_id, &done.revoked_session_ids)
        .await;
    Ok(Json(
        json!({ "message": "Đặt lại mật khẩu thành công, vui lòng đăng nhập lại" }),
    ))
}
