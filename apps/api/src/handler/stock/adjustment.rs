use application::dto::{
    line_order::ReorderLinesRequest,
    stock::CancelStockDocRequest,
    stock_adjustment::{
        AdjustmentLineRequest, CreateStockAdjustmentRequest, StockAdjustmentListQuery,
        UpdateAdjustmentLineRequest, UpdateStockAdjustmentRequest,
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    StockAdjustmentCreate, StockAdjustmentDelete, StockAdjustmentPost, StockAdjustmentUpdate,
    StockAdjustmentView,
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

pub async fn list_stock_adjustments_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockAdjustmentView>,
    ValidQuery(query): ValidQuery<StockAdjustmentListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_adjustment_service.list(granted, query).await?,
    ))
}

pub async fn get_stock_adjustment_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockAdjustmentView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_adjustment_service.get(granted, id).await?))
}

pub async fn create_stock_adjustment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateStockAdjustmentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .stock_adjustment_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_stock_adjustment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateStockAdjustmentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_adjustment_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_stock_adjustment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_adjustment_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_stock_adjustment_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AdjustmentLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_adjustment_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn update_stock_adjustment_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateAdjustmentLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_adjustment_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn delete_stock_adjustment_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_adjustment_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_stock_adjustment_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_adjustment_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn post_stock_adjustment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentPost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_adjustment_service
            .post(granted, &actor, id)
            .await?,
    ))
}

pub async fn cancel_stock_adjustment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockAdjustmentPost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelStockDocRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_adjustment_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
