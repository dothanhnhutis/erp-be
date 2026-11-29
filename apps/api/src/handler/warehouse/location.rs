//! Kho (cấp cao nhất). Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền nhận 403 trước 400/422.

use application::dto::warehouse::{
    CreateLocationRequest, LocationListQuery, UpdateLocationRequest,
};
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

/// `GET /warehouse/locations?page=&page_size=&q=&is_active=&usable=&sort=`
pub async fn list_locations_handler(
    State(state): State<AppState>,
    Require(granted): Require<WarehouseView>,
    ValidQuery(query): ValidQuery<LocationListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.location_service.list(granted, query).await?))
}

/// `GET /warehouse/locations/{id}`
pub async fn get_location_handler(
    State(state): State<AppState>,
    Require(granted): Require<WarehouseView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.location_service.get(granted, id).await?))
}

/// `POST /warehouse/locations` → 201.
pub async fn create_location_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateLocationRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.location_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /warehouse/locations/{id}` — `{code?, name?, address?, is_active?}`. `address: ""` = xoá địa chỉ.
pub async fn update_location_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateLocationRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .location_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

/// `DELETE /warehouse/locations/{id}` — xoá thật → 204; còn khu vực / đang được sử dụng → 409.
pub async fn delete_location_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.location_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
