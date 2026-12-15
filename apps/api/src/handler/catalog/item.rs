use application::dto::item::{
    CreateItemRequest, ItemListQuery, PutConversionRequest, UpdateItemRequest,
};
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

pub async fn list_items_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidQuery(query): ValidQuery<ItemListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.item_service.list(granted, query).await?))
}

pub async fn get_item_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.item_service.get(granted, id).await?))
}

pub async fn create_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateItemRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.item_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateItemRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.item_service.update(granted, &actor, id, body).await?,
    ))
}

pub async fn delete_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.item_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn put_conversion_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath((item_id, uom_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<PutConversionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (conversion, created) = state
        .item_service
        .put_conversion(granted, &actor, item_id, uom_id, body)
        .await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(conversion)))
}

pub async fn delete_conversion_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath((item_id, uom_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .item_service
        .delete_conversion(granted, &actor, item_id, uom_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
