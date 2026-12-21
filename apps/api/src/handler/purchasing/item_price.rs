use application::dto::item_price::{ItemPriceListQuery, LastOrderPriceQuery, PriceHistoryQuery};
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::PurchaseOrderView;
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{path::ValidPath, permission::Require, query::ValidQuery},
    helpers::excel::Excel,
    state::AppState,
};

pub async fn list_item_prices_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidQuery(query): ValidQuery<ItemPriceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.item_price_service.list(granted, query).await?))
}

pub async fn export_item_prices_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidQuery(query): ValidQuery<ItemPriceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state.item_price_service.export(granted, query).await?,
    ))
}

pub async fn item_price_history_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidPath(item_id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<PriceHistoryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .item_price_service
            .history(granted, item_id, query)
            .await?,
    ))
}

pub async fn last_order_price_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidQuery(query): ValidQuery<LastOrderPriceQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .item_price_service
            .last_order_price(granted, query)
            .await?,
    ))
}
