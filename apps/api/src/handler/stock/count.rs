//! Phiếu kiểm kê. Thứ tự extractor: `Require<P>` trước path/query/body.
//!
//! Người không có `STOCK_COUNT_POST` nhận chi tiết phiếu không có tồn sổ / chênh lệch (đếm mù).

use application::dto::{
    stock::CancelStockDocRequest,
    stock_count::{
        AddCountLineRequest, CreateStockCountRequest, StockCountListQuery, UpdateCountLineRequest,
        UpdateStockCountRequest,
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

/// `GET /stock-counts?page=&page_size=&q=&status=&location_id=&zone_id=&date_from=&date_to=&sort=`
pub async fn list_stock_counts_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockCountView>,
    ValidQuery(query): ValidQuery<StockCountListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_count_service.list(granted, query).await?))
}

/// `GET /stock-counts/{id}` — phần đầu phiếu + các dòng (đếm mù theo quyền).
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

/// `POST /stock-counts` — `{location_id, zone_id?, storage_bin_id?, notes?}` → 201.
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

/// `PATCH /stock-counts/{id}` — chỉ phiếu nháp.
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

/// `DELETE /stock-counts/{id}` — chỉ phiếu nháp → 204.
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

/// `POST /stock-counts/{id}/start` — DRAFT → COUNTING: khoá vị trí, chụp tồn sổ thành dòng.
/// Vị trí đã thuộc phiếu khác đang đếm → 409.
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

/// `POST /stock-counts/{id}/lines` — lô tìm thấy ngoài danh sách → 201.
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

/// `PATCH /stock-counts/{id}/lines/{line_id}` — `{counted_qty_base?, notes?}`.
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

/// `POST /stock-counts/{id}/post` — COUNTING → POSTED. Còn dòng chưa đếm → 422.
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

/// `POST /stock-counts/{id}/cancel` — `{reason}`; đang đếm → mở khoá vị trí; đã ghi sổ → đảo.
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
