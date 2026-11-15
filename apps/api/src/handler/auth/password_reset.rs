use application::dto::password_reset::{
    ForgotPasswordRequest, PasswordResetInfoRequest, ResetPasswordRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use serde_json::json;

use crate::{errors::ApiError, extractors::validate::ValidatedBodyJson, state::AppState};

const FORGOT_PASSWORD_ACCEPTED: &str =
    "Nếu email thuộc một tài khoản trong hệ thống, bạn sẽ nhận được hướng dẫn trong vài phút";

/// Public: user quên mật khẩu nhập email.
///
/// Luôn trả 202 cùng một message, và tra user + ghi outbox chạy NỀN sau khi đã trả lời
/// → nội dung lẫn thời gian phản hồi như nhau dù email có tài khoản hay không (chống dò email).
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

/// Public: trang đặt lại mật khẩu hỏi trước khi hiện form — link còn dùng được không + email.
/// POST thay vì GET để token nằm trong body, không lọt vào access log.
pub async fn reset_password_check_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<PasswordResetInfoRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.password_reset_service.inspect(body).await?))
}

/// Public: đặt mật khẩu mới bằng link trong email → đăng xuất mọi thiết bị.
/// Không tự đăng nhập: frontend chuyển sang trang login.
pub async fn reset_password_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<ResetPasswordRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let done = state.password_reset_service.reset(body).await?;
    // DB đã thu hồi phiên; tombstone cache để access token đang dùng bị chặn ngay.
    state
        .auth_service
        .evict_sessions(done.user_id, &done.revoked_session_ids)
        .await;
    Ok(Json(
        json!({ "message": "Đặt lại mật khẩu thành công, vui lòng đăng nhập lại" }),
    ))
}
