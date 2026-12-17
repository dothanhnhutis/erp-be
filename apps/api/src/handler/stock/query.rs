use application::dto::stock::{
    BalanceListQuery, MovementListQuery, StockCardParams, StockSummaryQuery,
};
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::StockView;
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{path::ValidPath, permission::Require, query::ValidQuery},
    helpers::excel::Excel,
    state::AppState,
};

pub async fn list_balances_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<BalanceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_query_service.balances(granted, query).await?,
    ))
}

pub async fn list_movements_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<MovementListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_query_service.movements(granted, query).await?,
    ))
}

pub async fn stock_card_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(item_id): ValidPath<Uuid>,
    ValidQuery(params): ValidQuery<StockCardParams>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_query_service
            .stock_card(granted, item_id, params)
            .await?,
    ))
}

pub async fn stock_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<StockSummaryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_query_service.summary(granted, query).await?,
    ))
}

pub async fn export_balances_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<BalanceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .stock_query_service
            .export_balances(granted, query)
            .await?,
    ))
}

pub async fn export_movements_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<MovementListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .stock_query_service
            .export_movements(granted, query)
            .await?,
    ))
}

pub async fn export_stock_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<StockSummaryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .stock_query_service
            .export_summary(granted, query)
            .await?,
    ))
}

pub async fn export_stock_card_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(item_id): ValidPath<Uuid>,
    ValidQuery(params): ValidQuery<StockCardParams>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .stock_query_service
            .export_stock_card(granted, item_id, params)
            .await?,
    ))
}
