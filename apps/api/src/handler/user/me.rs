use application::dto::user::UserResponse;
use axum::{Json, http::StatusCode, response::IntoResponse};

use crate::{errors::ApiError, extractors::user::Me};

pub async fn me_handler(
    Me(user): Me,
    // UserSession(session): UserSession,
    // CurrentActor(actor): CurrentActor,
    // Require(granted): Require<UserView>,
) -> Result<impl IntoResponse, ApiError> {
    // Không trả thẳng entity `User`: nó có `password_hash`.
    Ok((StatusCode::OK, Json(UserResponse::from(user))))
}
