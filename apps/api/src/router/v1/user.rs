use application::services::avatar_service::MAX_UPLOAD_BYTES;
use axum::{
    Router,
    extract::{DefaultBodyLimit, FromRef},
    middleware::from_fn_with_state,
    routing::{delete, get, post, put},
};

use crate::{
    handler::user::{
        avatar::{delete_avatar_handler, upload_avatar_handler},
        create::create_user_handler,
        manage::{
            assignable_roles_handler, delete_user_handler, get_user_handler, list_users_handler,
            update_user_handler, update_user_status_handler,
        },
        me::{change_password_handler, me_handler, update_me_handler},
        resend_activation::resend_activation_handler,
        sessions::{
            list_my_sessions_handler, list_user_sessions_handler,
            revoke_all_user_sessions_handler, revoke_my_other_sessions_handler,
            revoke_my_session_handler, revoke_user_session_handler,
        },
    },
    middlewares::route_limit::{RouteLimit, policy, route_limit},
    state::AppState,
};

/// Phần đầu multipart (boundary, header của field) ngoài nội dung file.
const MULTIPART_OVERHEAD: usize = 64 * 1024;

pub fn create_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    // `/me` là segment tĩnh → được ưu tiên trước `/{id}`.
    Router::new()
        .route("/me", get(me_handler).patch(update_me_handler))
        .route("/me/password", put(change_password_handler))
        .route(
            "/me/avatar",
            put(upload_avatar_handler)
                .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES + MULTIPART_OVERHEAD))
                .layer(from_fn_with_state(
                    RouteLimit::new(state, &policy::AVATAR_UPLOAD),
                    route_limit,
                ))
                .delete(delete_avatar_handler),
        )
        .route("/me/sessions", get(list_my_sessions_handler))
        .route(
            "/me/sessions/revoke-others",
            post(revoke_my_other_sessions_handler),
        )
        .route("/me/sessions/{session_id}", delete(revoke_my_session_handler))
        .route("/", get(list_users_handler).post(create_user_handler))
        // Segment tĩnh → được ưu tiên trước `/{id}`.
        .route("/assignable-roles", get(assignable_roles_handler))
        .route(
            "/{id}",
            get(get_user_handler)
                .patch(update_user_handler)
                .delete(delete_user_handler),
        )
        .route("/{id}/status", put(update_user_status_handler))
        .route("/{id}/activation-email", post(resend_activation_handler))
        .route(
            "/{id}/sessions",
            get(list_user_sessions_handler).delete(revoke_all_user_sessions_handler),
        )
        .route(
            "/{id}/sessions/{session_id}",
            delete(revoke_user_session_handler),
        )
}
