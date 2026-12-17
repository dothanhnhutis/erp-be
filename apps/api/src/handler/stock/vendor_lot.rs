use application::{
    dto::stock::{
        CoaNameSuggestionQuery, CreateVendorLotRequest, UpdateVendorLotRequest, VendorLotListQuery,
    },
    errors::AppError,
    media::coa::MAX_COA_BYTES,
    services::stock::vendor_lot::COA_TOO_LARGE,
};
use axum::{
    Json,
    extract::{Multipart, State},
    http::StatusCode,
    response::IntoResponse,
};
use domain::permissions::{LotUpdate, StockView};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
        query::ValidQuery,
        validate::ValidatedBodyJson,
    },
    handler::upload::read_upload,
    state::AppState,
};

pub async fn list_vendor_lots_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<VendorLotListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_lot_service.list(granted, query).await?))
}

pub async fn get_vendor_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_lot_service.get(granted, id).await?))
}

pub async fn suggest_coa_name_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<CoaNameSuggestionQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_lot_service
            .suggest_coa_name(granted, query)
            .await?,
    ))
}

pub async fn create_vendor_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateVendorLotRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .vendor_lot_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_vendor_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateVendorLotRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_lot_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_vendor_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.vendor_lot_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn upload_coa_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let upload = read_upload(&mut multipart, MAX_COA_BYTES, COA_TOO_LARGE).await?;
    if !upload.fields.is_empty() {
        return Err(AppError::Validation("Upload COA chỉ nhận field `file`".into()).into());
    }
    Ok(Json(
        state
            .vendor_lot_service
            .upload_coa(granted, &actor, id, upload.file_name, upload.bytes)
            .await?,
    ))
}

pub async fn remove_coa_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_lot_service
            .remove_coa(granted, &actor, id)
            .await?,
    ))
}

pub async fn download_coa_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_lot_service
            .download_coa(granted, &actor, id)
            .await?,
    ))
}
