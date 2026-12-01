//! Khoá sổ kho theo tháng. Kỳ trên đường dẫn dạng `YYYY-MM` (service kiểm định dạng).
//! Thứ tự extractor: `Require<P>` trước path/body.

use application::dto::inventory_period::ReopenPeriodRequest;
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::{InventoryPeriodClose, StockView};

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

/// `GET /inventory-periods` — các kỳ đã từng khoá + kỳ cần khoá tiếp theo.
pub async fn list_inventory_periods_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.inventory_period_service.list(granted).await?))
}

/// `GET /inventory-periods/{period}` — kỳ + kiểm tra trước khi khoá (kiểm kê đang đếm, phiếu
/// nháp còn ngày trong kỳ).
pub async fn get_inventory_period_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(period): ValidPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.inventory_period_service.get(granted, &period).await?,
    ))
}

/// `POST /inventory-periods/{period}/close` — khoá sổ + chụp tồn cuối kỳ.
pub async fn close_inventory_period_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<InventoryPeriodClose>,
    ValidPath(period): ValidPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .inventory_period_service
            .close(granted, &actor, &period)
            .await?,
    ))
}

/// `POST /inventory-periods/{period}/reopen` — `{reason}`; chỉ kỳ khoá gần nhất.
pub async fn reopen_inventory_period_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<InventoryPeriodClose>,
    ValidPath(period): ValidPath<String>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReopenPeriodRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .inventory_period_service
            .reopen(granted, &actor, &period, body)
            .await?,
    ))
}
