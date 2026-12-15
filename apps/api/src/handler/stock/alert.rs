use application::dto::stock_alert::{ExpiringAlertQuery, LowStockAlertQuery, RetestAlertQuery};
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::StockView;

use crate::{
    errors::ApiError,
    extractors::{permission::Require, query::ValidQuery},
    state::AppState,
};

pub async fn expiring_alerts_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<ExpiringAlertQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_alert_service.expiring(granted, query).await?,
    ))
}

pub async fn retest_due_alerts_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<RetestAlertQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_alert_service.retest_due(granted, query).await?,
    ))
}

pub async fn low_stock_alerts_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<LowStockAlertQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_alert_service.low_stock(granted, query).await?,
    ))
}

pub async fn alert_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_alert_service.summary(granted).await?))
}
