//! Lô nội bộ: xem (quyền `STOCK_VIEW`), gắn / gỡ lô NCC (quyền `LOT_UPDATE`).

use application::dto::stock::{LotListQuery, UpdateLotRequest};
use axum::{Json, extract::State, response::IntoResponse};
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
    state::AppState,
};

/// `GET /lots?page=&page_size=&q=&item_id=&status=&vendor_lot_id=&has_stock=&bin_type=&expired=&sort=`
pub async fn list_lots_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<LotListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.list(granted, query).await?))
}

/// `GET /lots/{id}` — lô + tồn theo vị trí (sổ của lô: `GET /stock/movements?lot_id=`).
pub async fn get_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.get(granted, id).await?))
}

/// `PATCH /lots/{id}` `{"vendor_lot_id": "…" | null}` — lô đã qua QC chỉ gắn được lần đầu → 409.
pub async fn update_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateLotRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.lot_service.update(granted, &actor, id, body).await?,
    ))
}
