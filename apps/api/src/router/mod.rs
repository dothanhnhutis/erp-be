pub mod v1;

use crate::{
    middlewares::{
        http_layers::{compression_layer, cors_layer},
        rate_limit::rate_limit,
    },
    router::v1::router_v1,
    state::AppState,
};
use axum::{
    Json, Router,
    extract::{FromRef, State},
    http::StatusCode,
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;

const READY_TIMEOUT: Duration = Duration::from_secs(3);

async fn health_route() -> &'static str {
    "Ok"
}

async fn ready_route(State(state): State<AppState>) -> Response {
    let mut redis = state.redis.clone();
    let ping = redis::cmd("PING");
    let (postgres, redis) = tokio::join!(
        timeout(
            READY_TIMEOUT,
            sqlx::query("SELECT 1").execute(&state.pg_pool)
        ),
        timeout(READY_TIMEOUT, ping.query_async::<String>(&mut redis)),
    );
    let (postgres, redis) = (matches!(postgres, Ok(Ok(_))), matches!(redis, Ok(Ok(_))));
    let status = if postgres && redis {
        StatusCode::OK
    } else {
        tracing::error!(postgres, redis, "chưa sẵn sàng nhận request");
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(json!({ "postgres": postgres, "redis": redis })),
    )
        .into_response()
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

    let app = Router::new()
        .route("/health", get(health_route))
        .route("/health/ready", get(ready_route))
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
