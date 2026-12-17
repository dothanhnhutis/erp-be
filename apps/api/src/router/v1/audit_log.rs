use axum::{Router, extract::FromRef, routing::get};

use crate::{
    handler::audit_log::{
        get_audit_log_handler, list_audit_logs_handler, list_audit_tables_handler,
    },
    state::AppState,
};

pub fn create_audit_log_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_audit_logs_handler))
        .route("/tables", get(list_audit_tables_handler))
        .route("/{id}", get(get_audit_log_handler))
}
