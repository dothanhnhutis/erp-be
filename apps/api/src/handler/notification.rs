//! Thông báo trong app của chính user đang đăng nhập (không cần quyền riêng).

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

/// `GET /notifications?page=&page_size=&unread_only=&type=` — mới nhất trước.
pub async fn list_notifications_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidQuery(query): ValidQuery<NotificationListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.notification_service.list(&actor, query).await?))
}

/// `GET /notifications/unread-count` → `{"count": n}`
pub async fn unread_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.notification_service.unread_count(&actor).await?))
}

/// `POST /notifications/{id}/read` → 204 (đã đọc từ trước vẫn 204; không phải của mình → 404).
pub async fn mark_read_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.notification_service.mark_read(&actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /notifications/read-all` → `{"updated": n}`
pub async fn mark_all_read_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.notification_service.mark_all_read(&actor).await?,
    ))
}

/// `GET /notifications/preferences` — các loại mình nhận được + bật / tắt email.
pub async fn get_preferences_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.notification_service.preferences(&actor).await?))
}

/// `PUT /notifications/preferences` `{"items": [{"type", "email_enabled"}]}`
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

/// `GET /notifications/stream` (SSE). erp-web mở bằng
/// `new EventSource(url, { withCredentials: true })`; nối lại thì trình duyệt tự gửi
/// `Last-Event-ID` → gửi bù tối đa 50 thông báo (lỡ nhiều hơn → `resync`).
/// Quá 5 kết nối của cùng user trên một instance → 429.
pub async fn notification_stream_handler(
    State(state): State<AppState>,
    Me(user): Me,
    UserSession(session): UserSession,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    // Đăng ký trước rồi mới đọc bù: thông báo đến xen giữa có thể trùng, không bị sót.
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
