//! Tra cứu kho (chỉ đọc, quyền `STOCK_VIEW`).

use application::dto::stock::{
    BalanceListQuery, MovementListQuery, StockCardParams, StockSummaryQuery,
};
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::StockView;
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{path::ValidPath, permission::Require, query::ValidQuery},
    state::AppState,
};

/// `GET /stock/balances` — tồn hiện tại theo (lô, vị trí); mặc định bỏ dòng đã về 0, sắp FEFO.
pub async fn list_balances_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<BalanceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_query_service.balances(granted, query).await?,
    ))
}

/// `GET /stock/movements` — sổ kho, mới nhất trước.
pub async fn list_movements_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<MovementListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_query_service.movements(granted, query).await?,
    ))
}

/// `GET /stock/items/{item_id}/card?from=&to=` — thẻ kho: tồn đầu, nhập, xuất, tồn cuối + dòng.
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

/// `GET /stock/summary?from=&to=` — báo cáo nhập – xuất – tồn theo hàng hoá.
pub async fn stock_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<StockSummaryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_query_service.summary(granted, query).await?,
    ))
}
