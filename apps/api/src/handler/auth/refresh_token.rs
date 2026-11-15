use application::{dto::auth::ClientContext, errors::AppError};
use axum::{
    extract::{ConnectInfo, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use std::net::SocketAddr;

use crate::{
    errors::ApiError,
    extractors::refresh_token::RefreshToken,
    helpers::{
        client_ip::client_ip,
        cookie::{auth_response, clear_auth_cookies, user_agent},
    },
    state::AppState,
};

pub async fn refresh_token_handler(
    State(state): State<AppState>,
    jar: CookieJar,
    headers: HeaderMap,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    token: Result<RefreshToken, ApiError>,
) -> Response {
    let result = async {
        let RefreshToken { session_id, secret } = token?;
        let ctx = ClientContext {
            user_agent: user_agent(&headers),
            ip_address: Some(client_ip(&headers, peer, &state.config.trusted_proxies).to_string()),
        };
        Ok::<_, ApiError>(state.auth_service.refresh(session_id, &secret, ctx).await?)
    }
    .await;

    match result {
        Ok((response, device_type)) => auth_response(jar, &state, device_type, response),
        Err(e @ ApiError::Domain(AppError::Unauthorized(_))) => {
            (clear_auth_cookies(jar, &state), e).into_response()
        }
        Err(e) => e.into_response(),
    }
}
