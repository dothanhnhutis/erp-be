use axum::{Router, extract::FromRef, routing::get};

use crate::{
    handler::operation_mode::{
        change_operation_mode_handler, get_operation_mode_handler, operation_mode_overview_handler,
    },
    state::AppState,
};

pub fn create_operation_mode_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(get_operation_mode_handler).put(change_operation_mode_handler),
        )
        .route("/overview", get(operation_mode_overview_handler))
}
