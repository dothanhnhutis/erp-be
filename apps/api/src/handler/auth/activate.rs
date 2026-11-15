use application::dto::user::{ActivateAccountRequest, ActivationInfoRequest};
use axum::{Json, extract::State, response::IntoResponse};
use serde_json::json;

use crate::{errors::ApiError, extractors::validate::ValidatedBodyJson, state::AppState};

/// Public: trang kích hoạt hỏi trước khi hiện form — link còn dùng được không,
/// và email + tên hiển thị (admin đã nhập) để điền sẵn.
/// POST thay vì GET để token nằm trong body, không lọt vào access log.
pub async fn activate_check_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<ActivationInfoRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.activation_service.inspect(body).await?))
}

/// Public: user mở link trong email kích hoạt → đặt mật khẩu + tên hiển thị → tài khoản ACTIVE.
/// Không tự đăng nhập: frontend chuyển sang trang login.
pub async fn activate_handler(
    State(state): State<AppState>,
    ValidatedBodyJson(body): ValidatedBodyJson<ActivateAccountRequest>,
) -> Result<impl IntoResponse, ApiError> {
    state.activation_service.activate(body).await?;
    Ok(Json(
        json!({ "message": "Kích hoạt tài khoản thành công, vui lòng đăng nhập" }),
    ))
}
