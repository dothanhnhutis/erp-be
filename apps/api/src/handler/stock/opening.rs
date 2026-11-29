//! Phiếu tồn đầu kỳ + dòng. Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền
//! nhận 403 trước 400/422.

use application::dto::{
    stock::CancelStockDocRequest,
    stock_opening::{
        CreateStockOpeningRequest, OpeningLineRequest, StockOpeningListQuery,
        UpdateOpeningLineRequest, UpdateStockOpeningRequest,
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    StockOpeningCreate, StockOpeningDelete, StockOpeningPost, StockOpeningUpdate, StockOpeningView,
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

/// `GET /stock-openings?page=&page_size=&q=&status=&item_id=&date_from=&date_to=&sort=`
pub async fn list_stock_openings_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockOpeningView>,
    ValidQuery(query): ValidQuery<StockOpeningListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_opening_service.list(granted, query).await?,
    ))
}

/// `GET /stock-openings/{id}` — phần đầu phiếu + các dòng.
pub async fn get_stock_opening_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockOpeningView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_opening_service.get(granted, id).await?))
}

/// `POST /stock-openings` → 201 (chi tiết phiếu). Dòng sai → 422 liệt kê từng dòng.
pub async fn create_stock_opening_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockOpeningCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateStockOpeningRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .stock_opening_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /stock-openings/{id}` — `{opening_date?, notes?}`; chỉ phiếu nháp (khác → 409).
pub async fn update_stock_opening_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockOpeningUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateStockOpeningRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_opening_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

/// `DELETE /stock-openings/{id}` — chỉ phiếu nháp → 204; đã ghi sổ → 409 (hãy huỷ).
pub async fn delete_stock_opening_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockOpeningDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_opening_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /stock-openings/{id}/lines` → 201 (chi tiết phiếu). Chỉ phiếu nháp.
pub async fn add_stock_opening_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockOpeningUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<OpeningLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_opening_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `PATCH /stock-openings/{id}/lines/{line_id}` → chi tiết phiếu.
pub async fn update_stock_opening_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockOpeningUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateOpeningLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_opening_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

/// `DELETE /stock-openings/{id}/lines/{line_id}` → 204.
pub async fn delete_stock_opening_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockOpeningUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_opening_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /stock-openings/{id}/post` — DRAFT → POSTED: tạo lô, ghi tồn + giá vốn.
pub async fn post_stock_opening_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockOpeningPost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_opening_service
            .post(granted, &actor, id)
            .await?,
    ))
}

/// `POST /stock-openings/{id}/cancel` — `{reason}`; POSTED → CANCELLED (đảo bút toán). Hàng đã
/// xuất / chuyển bớt → 409.
pub async fn cancel_stock_opening_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockOpeningPost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelStockDocRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_opening_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
