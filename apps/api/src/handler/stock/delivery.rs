use std::net::SocketAddr;

use application::dto::delivery::ConfirmDeliveryRequest;
use axum::{
    Json,
    extract::{ConnectInfo, Path, State},
    http::HeaderMap,
    response::IntoResponse,
};
use domain::permissions::StockIssueView;
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{path::ValidPath, permission::Require, validate::ValidatedBodyJson},
    helpers::{client_ip::client_ip, cookie::user_agent},
    state::AppState,
};

pub async fn delivery_note_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockIssueView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.delivery_service.note(granted, id).await?))
}

pub async fn public_delivery_handler(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.delivery_service.public(&token).await?))
}

pub async fn confirm_delivery_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    ValidatedBodyJson(body): ValidatedBodyJson<ConfirmDeliveryRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let ip = client_ip(&headers, peer, &state.config.trusted_proxies).to_string();
    Ok(Json(
        state
            .delivery_service
            .confirm(&token, body, Some(ip), user_agent(&headers))
            .await?,
    ))
}
