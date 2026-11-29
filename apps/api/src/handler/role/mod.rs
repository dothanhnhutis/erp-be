//! Quản trị vai trò + danh mục quyền.
//! Thứ tự extractor: `Require<P>` đặt trước path/query/body → thiếu quyền nhận 403 trước 400/422.
//! Luật theo dữ liệu (chống leo thang, vai trò hệ thống, chặn xoá khi còn user) nằm trong `RoleService`.

use application::dto::role::{CreateRoleRequest, RoleListQuery, UpdateRoleRequest};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{RoleCreate, RoleDelete, RoleUpdate, RoleView};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
        query::ValidQuery,
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

/// `GET /roles?page=&page_size=&q=&status=&sort=` (sort: `cột[:asc|desc],...`)
pub async fn list_roles_handler(
    State(state): State<AppState>,
    Require(granted): Require<RoleView>,
    ValidQuery(query): ValidQuery<RoleListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.role_service.list(granted, query).await?))
}

/// `GET /roles/{id}`
pub async fn get_role_handler(
    State(state): State<AppState>,
    Require(granted): Require<RoleView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.role_service.get(granted, id).await?))
}

/// `POST /roles` → 201.
pub async fn create_role_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<RoleCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateRoleRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let role = state.role_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(role)))
}

/// `PATCH /roles/{id}` — `{name?, description?, status?, permission_codes?}`.
pub async fn update_role_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<RoleUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateRoleRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.role_service.update(granted, &actor, id, body).await?,
    ))
}

/// `DELETE /roles/{id}` — xoá thật → 204; còn user đang dùng → 409.
pub async fn delete_role_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<RoleDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.role_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /permissions` — danh mục quyền (không phân trang) để dựng ô chọn quyền.
pub async fn list_permissions_handler(
    State(state): State<AppState>,
    Require(granted): Require<RoleView>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.role_service.permissions(granted).await?))
}
