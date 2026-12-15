use application::dto::purchasing::{
    CreateVendorRequest, PutVendorItemRequest, UpdateVendorRequest, VendorItemListQuery,
    VendorListQuery,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{VendorCreate, VendorDelete, VendorUpdate, VendorView};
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

pub async fn list_vendors_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorView>,
    ValidQuery(query): ValidQuery<VendorListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_service.list(granted, query).await?))
}

pub async fn get_vendor_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_service.get(granted, id).await?))
}

pub async fn create_vendor_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateVendorRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.vendor_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_vendor_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateVendorRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_vendor_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.vendor_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_vendor_items_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorView>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<VendorItemListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.vendor_service.list_items(granted, id, query).await?,
    ))
}

pub async fn put_vendor_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorUpdate>,
    ValidPath((vendor_id, item_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<PutVendorItemRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (record, created) = state
        .vendor_service
        .put_item(granted, &actor, vendor_id, item_id, body)
        .await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(record)))
}

pub async fn delete_vendor_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorUpdate>,
    ValidPath((vendor_id, item_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .vendor_service
        .delete_item(granted, &actor, vendor_id, item_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
