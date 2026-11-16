//! Tài khoản của tôi: xem, sửa tên hiển thị, đổi mật khẩu.

use std::net::SocketAddr;

use application::dto::{
    account::{ChangePasswordRequest, ChangePasswordResponse, MeResponse, UpdateMeRequest},
    user::UserResponse,
};
use axum::{
    Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};

use crate::{
    errors::ApiError,
    extractors::{session::UserSession, user::Me, validate::ValidatedBodyJson},
    helpers::client_ip::client_ip,
    state::AppState,
};

/// `GET /users/me` — kèm ảnh đại diện (đọc DB mỗi lần, không nằm trong cache phiên).
pub async fn me_handler(
    State(state): State<AppState>,
    Me(user): Me,
) -> Result<impl IntoResponse, ApiError> {
    let avatar = state.avatar_service.current(user.id).await?;
    // Không trả thẳng entity `User`: nó có `password_hash`.
    Ok((
        StatusCode::OK,
        Json(MeResponse {
            user: UserResponse::from(user),
            avatar,
        }),
    ))
}

/// `PATCH /users/me` — `{username?}`.
pub async fn update_me_handler(
    State(state): State<AppState>,
    Me(user): Me,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateMeRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let updated = state.account_service.update_me(user.id, body).await?;
    // Các phiên của user đang cache bản user cũ → xoá cache để /users/me thấy tên mới ngay.
    state.auth_service.refresh_cached_user(user.id).await;
    let avatar = state.avatar_service.current(user.id).await?;
    Ok(Json(MeResponse {
        user: updated,
        avatar,
    }))
}

/// `PUT /users/me/password` — `{current_password, new_password}`. Giữ phiên hiện tại,
/// đăng xuất mọi thiết bị khác.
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
    state.auth_service.evict_sessions(session.user_id, revoked).await;
    // Bản cache của phiên hiện tại còn giữ hash mật khẩu cũ.
    state.auth_service.refresh_cached_user(session.user_id).await;
    Ok(Json(ChangePasswordResponse {
        message: "Đã đổi mật khẩu",
        revoked_sessions: revoked.len(),
    }))
}
