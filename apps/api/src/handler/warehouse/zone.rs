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

pub async fn list_zones_handler(
    State(state): State<AppState>,
    Require(granted): Require<WarehouseView>,
    ValidQuery(query): ValidQuery<ZoneListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.zone_service.list(granted, query).await?))
}

pub async fn get_zone_handler(
    State(state): State<AppState>,
    Require(granted): Require<WarehouseView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.zone_service.get(granted, id).await?))
}

pub async fn create_zone_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateZoneRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.zone_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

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

pub async fn delete_zone_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<WarehouseDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.zone_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
