//! Đơn vị tính. Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền nhận 403 trước 400/422.

use application::dto::item::{CreateUomRequest, UomListQuery, UpdateUomRequest};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{ItemCreate, ItemDelete, ItemUpdate, ItemView};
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

/// `GET /uoms?page=&page_size=&q=&dimension=&is_system=&is_active=&sort=`
pub async fn list_uoms_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidQuery(query): ValidQuery<UomListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.uom_service.list(granted, query).await?))
}

/// `GET /uoms/{id}`
pub async fn get_uom_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.uom_service.get(granted, id).await?))
}

/// `POST /uoms` → 201 — `{code, name, dimension, ratio_to_anchor?}` (PACK không có tỉ lệ).
pub async fn create_uom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateUomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.uom_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /uoms/{id}` — `{code?, name?, is_active?}`. Đổi mã đơn vị chuẩn → 409.
pub async fn update_uom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateUomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.uom_service.update(granted, &actor, id, body).await?,
    ))
}

/// `DELETE /uoms/{id}` — xoá thật → 204; đơn vị chuẩn / đang được hàng hoá dùng → 409.
pub async fn delete_uom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.uom_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
