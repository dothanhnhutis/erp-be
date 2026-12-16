use std::net::SocketAddr;

use application::{
    authz::Actor,
    dto::{
        account::{ChangePasswordRequest, ChangePasswordResponse, MeResponse, UpdateMeRequest},
        user::UserResponse,
    },
};
use axum::{
    Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};

use crate::{
    errors::ApiError,
    extractors::{
        permission::CurrentActor, session::UserSession, user::Me, validate::ValidatedBodyJson,
    },
    helpers::client_ip::client_ip,
    state::AppState,
};

async fn me_response(
    state: &AppState,
    actor: &Actor,
    user: UserResponse,
) -> Result<MeResponse, ApiError> {
    let avatar = state.avatar_service.current(user.id).await?;
    let roles = state.account_service.roles(user.id).await?;
    Ok(MeResponse {
        user,
        avatar,
        permissions: actor.permission_codes(),
        roles,
    })
}

pub async fn me_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Me(user): Me,
) -> Result<impl IntoResponse, ApiError> {
    let me = me_response(&state, &actor, UserResponse::from(user)).await?;
    Ok((StatusCode::OK, Json(me)))
}

pub async fn update_me_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Me(user): Me,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateMeRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let updated = state.account_service.update_me(user.id, body).await?;
    state.auth_service.refresh_cached_user(user.id).await;
    Ok(Json(me_response(&state, &actor, updated).await?))
}

pub async fn change_password_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    UserSession(session): UserSession,
    ValidatedBodyJson(body): ValidatedBodyJson<ChangePasswordRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let ip = client_ip(&headers, peer, &state.config.trusted_proxies).to_string();
    let done = state
        .account_service
        .change_password(session.user_id, session.id, &ip, body)
        .await?;

    let revoked = &done.revoked_session_ids;
    state
        .auth_service
        .evict_sessions(session.user_id, revoked)
        .await;
    state
        .auth_service
        .refresh_cached_user(session.user_id)
        .await;
    Ok(Json(ChangePasswordResponse {
        message: "Đã đổi mật khẩu",
        revoked_sessions: revoked.len(),
    }))
}
