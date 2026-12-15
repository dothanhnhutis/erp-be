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

pub async fn resend_activation_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserCreate>,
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
