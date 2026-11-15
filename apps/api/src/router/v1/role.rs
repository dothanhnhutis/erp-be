use axum::{Router, extract::FromRef, routing::get};

use crate::{
    handler::role::{
        create_role_handler, delete_role_handler, get_role_handler, list_permissions_handler,
        list_roles_handler, update_role_handler,
    },
    state::AppState,
};

/// `/roles`
pub fn create_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_roles_handler).post(create_role_handler))
        .route(
            "/{id}",
            get(get_role_handler)
                .patch(update_role_handler)
                .delete(delete_role_handler),
        )
}

/// `/permissions`
pub fn create_permission_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().route("/", get(list_permissions_handler))
}
