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
