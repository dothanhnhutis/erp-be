use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::UserCreate;
use serde_json::json;
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
    },
    state::AppState,
};

/// Gửi lại email kích hoạt cho user đang chờ kích hoạt. Ai được tạo (mời) user thì được gửi lại.
/// 202: đã xếp lịch, erp-worker gửi mail. 404 / 409 (đã kích hoạt) / 429 (vừa gửi, có `Retry-After`).
pub async fn resend_activation_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserCreate>, // trước Path → user không có quyền nhận 403 trước 400
    ValidPath(user_id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .user_service
        .resend_activation_email(granted, &actor, user_id)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "message": "Đã xếp lịch gửi lại email kích hoạt" })),
    ))
}
