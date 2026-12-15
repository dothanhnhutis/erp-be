use std::collections::VecDeque;

use application::{
    dto::notification::{NotificationListQuery, UpdateNotificationPreferencesRequest},
    security::tokens::Claims,
    services::notification::Backlog,
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath, permission::CurrentActor, query::ValidQuery, session::UserSession,
        user::Me, validate::ValidatedBodyJson,
    },
    notifications::{
        hub::HubEvent,
        stream::{StreamContext, sse},
    },
    state::AppState,
};

pub async fn list_notifications_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidQuery(query): ValidQuery<NotificationListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.notification_service.list(&actor, query).await?))
}

pub async fn unread_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.notification_service.unread_count(&actor).await?))
}

pub async fn mark_read_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.notification_service.mark_read(&actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn mark_all_read_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.notification_service.mark_all_read(&actor).await?,
    ))
}

pub async fn get_preferences_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.notification_service.preferences(&actor).await?))
}

pub async fn update_preferences_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateNotificationPreferencesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .notification_service
            .set_preferences(&actor, body)
            .await?,
    ))
}

pub async fn notification_stream_handler(
    State(state): State<AppState>,
    Me(user): Me,
    UserSession(session): UserSession,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let subscription = state.notification_hub.register(user.id)?;
    let last_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| Uuid::parse_str(v.trim()).ok());

    let mut initial = VecDeque::new();
    if let Some(after) = last_id {
        match state.notification_service.backlog(user.id, after).await? {
            Backlog::Items(items) => initial.extend(
                items
                    .into_iter()
                    .map(|n| HubEvent::Notification(Box::new(n))),
            ),
            Backlog::TooMany => initial.push_back(HubEvent::Resync),
        }
    }
    let unread = state.notification_service.unread_count_of(user.id).await?;
    initial.push_back(HubEvent::UnreadCount(unread));

    Ok(sse(StreamContext {
        initial,
        subscription,
        auth: state.auth_service.clone(),
        claims: Claims {
            sub: user.id,
            sid: session.id,
            iat: 0,
            exp: 0,
        },
        shutdown: state.shutdown.clone(),
    }))
}
