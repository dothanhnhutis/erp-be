use axum::{
    Router,
    extract::FromRef,
    routing::{get, post, put},
};

use crate::{
    handler::user::{
        create::create_user_handler,
        manage::{
            delete_user_handler, get_user_handler, list_users_handler, update_user_handler,
            update_user_status_handler,
        },
        me::me_handler,
        resend_activation::resend_activation_handler,
    },
    state::AppState,
};

pub fn create_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    // `/me` là segment tĩnh → được ưu tiên trước `/{id}`.
    Router::new()
        .route("/me", get(me_handler))
        .route("/", get(list_users_handler).post(create_user_handler))
        .route(
            "/{id}",
            get(get_user_handler)
                .patch(update_user_handler)
                .delete(delete_user_handler),
        )
        .route("/{id}/status", put(update_user_status_handler))
        .route("/{id}/activation-email", post(resend_activation_handler))
}
