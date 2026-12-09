//! Quản trị người dùng: danh sách, chi tiết, sửa, đổi trạng thái, xoá mềm.
//! Thứ tự extractor: `Require<P>` đặt trước path/query/body → thiếu quyền nhận 403 trước 400/422.
//! Luật theo dữ liệu (chống leo thang, không tự thao tác, Super Admin cuối) nằm trong `UserService`.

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

/// `GET /users?page=&page_size=&q=&status=&role_id=&sort=` (sort: `cột[:asc|desc],...`)
pub async fn list_users_handler(
    State(state): State<AppState>,
    Require(granted): Require<UserView>,
    ValidQuery(query): ValidQuery<UserListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.user_service.list(granted, query).await?))
}

/// `GET /users/assignable-roles` — vai trò người gọi gán được (ô chọn vai trò khi tạo / sửa user;
/// không cần `ROLE_VIEW`).
pub async fn assignable_roles_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<UserRoleAssign>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.user_service.assignable_roles(granted, &actor).await?,
    ))
}

/// `GET /users/{id}`
pub async fn get_user_handler(
    State(state): State<AppState>,
    Require(granted): Require<UserView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.user_service.get(granted, id).await?))
}

/// `PATCH /users/{id}` — `{username?, role_ids?}`.
pub async fn update_user_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    // Đổi tên cần USER_UPDATE, đổi vai trò cần USER_ROLE_ASSIGN (service kiểm theo body).
    _: RequireAny<UserUpdate, UserRoleAssign>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateUserRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let renamed = body.username.is_some();
    let user = state.user_service.update(&actor, id, body).await?;
    if renamed {
        // Phiên đang cache bản user cũ → xoá cache để /users/me của họ thấy tên mới ngay.
        state.auth_service.refresh_cached_user(id).await;
    }
    Ok(Json(user))
}

/// `PUT /users/{id}/status` — `{status: "ACTIVE" | "DEACTIVATED"}`.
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
    // DB đã thu hồi phiên; tombstone cache để access token đang dùng bị chặn ngay.
    state
        .auth_service
        .evict_sessions(id, &changed.revoked_sessions)
        .await;
    Ok(Json(changed.user))
}

/// `DELETE /users/{id}` — xoá mềm → 204.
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
