//! Cảnh báo kho (quyền `STOCK_VIEW`): lô sắp / đã hết hạn, lô đến ngày kiểm lại, hàng dưới tồn
//! tối thiểu, số đếm cho huy hiệu.

use application::dto::stock_alert::{ExpiringAlertQuery, LowStockAlertQuery, RetestAlertQuery};
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::StockView;

use crate::{
    errors::ApiError,
    extractors::{permission::Require, query::ValidQuery},
    state::AppState,
};

/// `GET /stock/alerts/expiring?within_days=&location_id=&item_type=&item_id=&status=&expired=&page=&page_size=`
/// — lô còn tồn sắp / đã hết hạn, hạn sớm nhất trước.
pub async fn expiring_alerts_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<ExpiringAlertQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_alert_service.expiring(granted, query).await?,
    ))
}

/// `GET /stock/alerts/retest-due?within_days=&location_id=&item_type=&item_id=&page=&page_size=`
/// — lô đã duyệt còn tồn, đến / sắp đến ngày kiểm lại.
pub async fn retest_due_alerts_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<RetestAlertQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_alert_service.retest_due(granted, query).await?,
    ))
}

/// `GET /stock/alerts/low-stock?location_id=&item_type=&page=&page_size=` — hàng có tồn dùng
/// được + PO đang về thấp hơn tồn tối thiểu, kèm gợi ý lượng đặt.
pub async fn low_stock_alerts_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<LowStockAlertQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_alert_service.low_stock(granted, query).await?,
    ))
}

/// `GET /stock/alerts/summary` — số đếm cho huy hiệu.
pub async fn alert_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_alert_service.summary(granted).await?))
}
