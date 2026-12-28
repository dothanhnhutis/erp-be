use application::dto::{
    line_order::ReorderLinesRequest,
    stock::CancelStockDocRequest,
    stock_transfer::{
        CreateStockTransferRequest, StockTransferListQuery, TransferLineRequest,
        UpdateStockTransferRequest, UpdateTransferLineRequest,
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    StockTransferCreate, StockTransferDelete, StockTransferPost, StockTransferUpdate,
    StockTransferView,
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

pub async fn list_stock_transfers_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockTransferView>,
    ValidQuery(query): ValidQuery<StockTransferListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_transfer_service.list(granted, query).await?,
    ))
}

pub async fn get_stock_transfer_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockTransferView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_transfer_service.get(granted, id).await?))
}

pub async fn create_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateStockTransferRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .stock_transfer_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateStockTransferRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_transfer_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_stock_transfer_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<TransferLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_transfer_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn update_stock_transfer_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateTransferLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn delete_stock_transfer_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_transfer_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_stock_transfer_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn post_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferPost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .post(granted, &actor, id)
            .await?,
    ))
}

pub async fn cancel_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferPost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelStockDocRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
