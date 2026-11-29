use axum::{
    Router,
    extract::FromRef,
    routing::{get, post},
};

use crate::{
    handler::notification::{
        get_preferences_handler, list_notifications_handler, mark_all_read_handler,
        mark_read_handler, notification_stream_handler, unread_count_handler,
        update_preferences_handler,
    },
    state::AppState,
};

/// `/notifications`: hộp thư của chính user + SSE + tuỳ chọn email.
pub fn create_notification_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_notifications_handler))
        .route("/stream", get(notification_stream_handler))
        .route("/unread-count", get(unread_count_handler))
        .route("/read-all", post(mark_all_read_handler))
        .route("/{id}/read", post(mark_read_handler))
        .route(
            "/preferences",
            get(get_preferences_handler).put(update_preferences_handler),
        )
}
