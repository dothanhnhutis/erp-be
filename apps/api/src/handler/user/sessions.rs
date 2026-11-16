//! Phiên đăng nhập (thiết bị): của tôi (`/users/me/sessions`) và của user khác (admin có
//! `USER_SESSION_REVOKE`). Sau mỗi lần thu hồi: ghi tombstone cache để access token đang dùng
//! trên thiết bị đó bị chặn ngay, không đợi token hết hạn.

use application::dto::session::RevokedSessionsResponse;
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::UserSessionRevoke;
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
        session::UserSession,
    },
    state::AppState,
};

/// `GET /users/me/sessions`
pub async fn list_my_sessions_handler(
    State(state): State<AppState>,
    UserSession(session): UserSession,
) -> Result<impl IntoResponse, ApiError> {
    let list = state
        .session_service
        .list_mine(session.user_id, session.id)
        .await?;
    Ok(Json(list))
}

/// `DELETE /users/me/sessions/{session_id}` → 204.
pub async fn revoke_my_session_handler(
    State(state): State<AppState>,
    UserSession(session): UserSession,
    ValidPath(session_id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .session_service
        .revoke_mine(session.user_id, session.id, session_id)
        .await?;
    state
        .auth_service
        .evict_sessions(session.user_id, &[session_id])
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /users/me/sessions/revoke-others` — đăng xuất mọi thiết bị khác.
pub async fn revoke_my_other_sessions_handler(
    State(state): State<AppState>,
    UserSession(session): UserSession,
) -> Result<impl IntoResponse, ApiError> {
    let revoked = state
        .session_service
        .revoke_my_others(session.user_id, session.id)
        .await?;
    state
        .auth_service
        .evict_sessions(session.user_id, &revoked)
        .await;
    Ok(Json(RevokedSessionsResponse {
        revoked: revoked.len(),
    }))
}

/// `GET /users/{id}/sessions`
pub async fn list_user_sessions_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserSessionRevoke>,
    ValidPath(user_id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    let list = state
        .session_service
        .list_for_user(granted, &actor, user_id)
        .await?;
    Ok(Json(list))
}

/// `DELETE /users/{id}/sessions/{session_id}` → 204.
pub async fn revoke_user_session_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserSessionRevoke>,
    ValidPath((user_id, session_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .session_service
        .revoke_for_user(granted, &actor, user_id, session_id)
        .await?;
    state
        .auth_service
        .evict_sessions(user_id, &[session_id])
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /users/{id}/sessions` — đăng xuất user khỏi mọi thiết bị.
pub async fn revoke_all_user_sessions_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserSessionRevoke>,
    ValidPath(user_id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    let revoked = state
        .session_service
        .revoke_all_for_user(granted, &actor, user_id)
        .await?;
    state.auth_service.evict_sessions(user_id, &revoked).await;
    Ok(Json(RevokedSessionsResponse {
        revoked: revoked.len(),
    }))
}
