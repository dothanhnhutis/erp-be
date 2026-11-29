//! Khu vực trong kho. Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền nhận 403 trước 400/422.

use application::dto::warehouse::{CreateZoneRequest, UpdateZoneRequest, ZoneListQuery};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{WarehouseCreate, WarehouseDelete, WarehouseUpdate, WarehouseView};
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

/// `GET /warehouse/zones?page=&page_size=&q=&location_id=&zone_type=&is_active=&usable=&sort=`
pub async fn list_zones_handler(
    State(state): State<AppState>,
    Require(granted): Require<WarehouseView>,
    ValidQuery(query): ValidQuery<ZoneListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.zone_service.list(granted, query).await?))
}

/// `GET /warehouse/zones/{id}`
pub async fn get_zone_handler(
    State(state): State<AppState>,
    Require(granted): Require<WarehouseView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.zone_service.get(granted, id).await?))
}

/// `POST /warehouse/zones` → 201. Kho không tồn tại → 422; kho đang tắt → 409.
pub async fn create_zone_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateZoneRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.zone_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /warehouse/zones/{id}` — `{code?, name?, zone_type?, is_active?}`. Bật lại khi kho đang tắt → 409.
pub async fn update_zone_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateZoneRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.zone_service.update(granted, &actor, id, body).await?,
    ))
}

/// `DELETE /warehouse/zones/{id}` — xoá thật → 204; còn vị trí / đang được sử dụng → 409.
pub async fn delete_zone_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.zone_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
