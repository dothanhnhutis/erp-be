use axum::{Router, extract::FromRef, middleware::from_fn_with_state, routing::post};

use crate::{
    handler::auth::{
        activate::{activate_check_handler, activate_handler},
        login::login_handler,
        logout::logout_handler,
        password_reset::{
            forgot_password_handler, reset_password_check_handler, reset_password_handler,
        },
        refresh_token::refresh_token_handler,
    },
    middlewares::route_limit::{RouteLimit, RoutePolicy, policy, route_limit},
    state::AppState,
};

pub fn create_public_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    // Giới hạn riêng của route (cộng dồn với giới hạn chung); ngưỡng xem ở `route_limit::policy`.
    let limit = |policy: &'static RoutePolicy| {
        from_fn_with_state(RouteLimit::new(state.clone(), policy), route_limit)
    };

    Router::new()
        .route("/login", post(login_handler))
        .route("/refresh-token", post(refresh_token_handler))
        .route(
            "/activate",
            post(activate_handler).layer(limit(&policy::TOKEN_LINK)),
        )
        .route(
            "/activate/check",
            post(activate_check_handler).layer(limit(&policy::TOKEN_LINK)),
        )
        .route(
            "/forgot-password",
            post(forgot_password_handler).layer(limit(&policy::FORGOT_PASSWORD)),
        )
        .route(
            "/reset-password",
            post(reset_password_handler).layer(limit(&policy::TOKEN_LINK)),
        )
        .route(
            "/reset-password/check",
            post(reset_password_check_handler).layer(limit(&policy::TOKEN_LINK)),
        )
}

pub fn create_private_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().route("/logout", post(logout_handler))
}
