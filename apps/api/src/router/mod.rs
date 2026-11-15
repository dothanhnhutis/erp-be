pub mod v1;

use crate::{
    middlewares::{
        http_layers::{compression_layer, cors_layer},
        rate_limit::rate_limit,
    },
    router::v1::router_v1,
    state::AppState,
};
use axum::{Router, extract::FromRef, middleware::from_fn_with_state, routing::get};

async fn health_route() -> &'static str {
    "Ok"
}

fn router_version<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().nest("/v1", router_v1(state))
}

pub fn create_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let cors = cors_layer(&state.config.cors_allowed_origins);

    // Từ ngoài vào: CORS → nén → (/api: rate limit → auth → giới hạn route → handler).
    // Rate limit bọc mọi route dưới /api; /health (probe của orchestrator) không bị tính.
    let app = Router::new()
        .route("/health", get(health_route))
        .nest(
            "/api",
            router_version(state.clone()).layer(from_fn_with_state(state, rate_limit)),
        )
        .layer(compression_layer());

    match cors {
        Some(cors) => app.layer(cors),
        None => app,
    }
}
