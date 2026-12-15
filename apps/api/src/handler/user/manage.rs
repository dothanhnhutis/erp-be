use application::dto::user::{UpdateUserRequest, UpdateUserStatusRequest, UserListQuery};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{UserDeactivate, UserDelete, UserRoleAssign, UserUpdate, UserView};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require, RequireAny},
        query::ValidQuery,
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

pub async fn list_users_handler(
    State(state): State<AppState>,
    Require(granted): Require<UserView>,
    ValidQuery(query): ValidQuery<UserListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.user_service.list(granted, query).await?))
}

pub async fn assignable_roles_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserRoleAssign>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.user_service.assignable_roles(granted, &actor).await?,
    ))
}

pub async fn get_user_handler(
    State(state): State<AppState>,
    Require(granted): Require<UserView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.user_service.get(granted, id).await?))
}

pub async fn update_user_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    _: RequireAny<UserUpdate, UserRoleAssign>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateUserRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let renamed = body.username.is_some();
    let user = state.user_service.update(&actor, id, body).await?;
    if renamed {
        state.auth_service.refresh_cached_user(id).await;
    }
    Ok(Json(user))
}

pub async fn update_user_status_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserDeactivate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateUserStatusRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let changed = state
        .user_service
        .set_status(granted, &actor, id, body)
        .await?;
    state
        .auth_service
        .evict_sessions(id, &changed.revoked_sessions)
        .await;
    Ok(Json(changed.user))
}

pub async fn delete_user_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    let revoked = state.user_service.delete(granted, &actor, id).await?;
    state.auth_service.evict_sessions(id, &revoked).await;
    Ok(StatusCode::NO_CONTENT)
}
