use application::dto::user::CreateUserRequest;
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::UserCreate;

use crate::{
    errors::ApiError,
    extractors::{
        permission::{CurrentActor, Require},
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

/// Admin tạo user mới (PENDING_PASSWORD). Email kích hoạt được erp-worker gửi qua outbox.
/// Luật theo dữ liệu (role hợp lệ, chống leo thang quyền) nằm trong `UserService::create_user`.
pub async fn create_user_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserCreate>, // trước body → 403 trước 422
    ValidatedBodyJson(body): ValidatedBodyJson<CreateUserRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let user = state
        .user_service
        .create_user(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(user)))
}
