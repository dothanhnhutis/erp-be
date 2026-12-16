use application::dto::{
    stock::CancelStockDocRequest,
    stock_count::{
        AddCountLineRequest, CreateStockCountRequest, ScanCountPackageRequest, StockCountListQuery,
        UpdateCountLineRequest, UpdateStockCountRequest,
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    StockCountCreate, StockCountDelete, StockCountPost, StockCountUpdate, StockCountView,
};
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

pub async fn list_stock_counts_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockCountView>,
    ValidQuery(query): ValidQuery<StockCountListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_count_service.list(granted, query).await?))
}

pub async fn get_stock_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_count_service.get(granted, &actor, id).await?,
    ))
}

pub async fn create_stock_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateStockCountRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .stock_count_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_stock_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateStockCountRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_count_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_stock_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_count_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn start_stock_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_count_service.start(granted, &actor, id).await?,
    ))
}

pub async fn add_stock_count_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AddCountLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_count_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn update_stock_count_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCountLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_count_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn scan_stock_count_package_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ScanCountPackageRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_count_service
            .scan_package(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn post_stock_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountPost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_count_service.post(granted, &actor, id).await?,
    ))
}

pub async fn cancel_stock_count_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockCountPost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelStockDocRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_count_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
