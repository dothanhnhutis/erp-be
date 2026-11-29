//! Vị trí trong khu vực. Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền nhận 403 trước 400/422.

use application::dto::warehouse::{BinListQuery, CreateBinRequest, UpdateBinRequest};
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

/// `GET /warehouse/bins?page=&page_size=&q=&location_id=&zone_id=&bin_type=&is_active=&usable=&sort=`
pub async fn list_bins_handler(
    State(state): State<AppState>,
    Require(granted): Require<WarehouseView>,
    ValidQuery(query): ValidQuery<BinListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bin_service.list(granted, query).await?))
}

/// `GET /warehouse/bins/{id}`
pub async fn get_bin_handler(
    State(state): State<AppState>,
    Require(granted): Require<WarehouseView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bin_service.get(granted, id).await?))
}

/// `POST /warehouse/bins` → 201. Khu vực không tồn tại → 422; khu vực hoặc kho đang tắt → 409.
pub async fn create_bin_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateBinRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.bin_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /warehouse/bins/{id}` — `{code?, name?, bin_type?, is_active?}`. Bật lại khi khu vực hoặc kho đang tắt → 409.
pub async fn update_bin_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateBinRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.bin_service.update(granted, &actor, id, body).await?,
    ))
}

/// `DELETE /warehouse/bins/{id}` — xoá thật → 204; đang được sử dụng → 409.
pub async fn delete_bin_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.bin_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
