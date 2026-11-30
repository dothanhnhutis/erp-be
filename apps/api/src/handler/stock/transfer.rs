//! Phiếu chuyển kho + dòng. Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền
//! nhận 403 trước 400/422.

use application::dto::{
    stock::CancelStockDocRequest,
    stock_transfer::{
        CreateStockTransferRequest, StockTransferListQuery, TransferLineRequest,
        UpdateStockTransferRequest, UpdateTransferLineRequest,
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    StockTransferCreate, StockTransferDelete, StockTransferPost, StockTransferUpdate,
    StockTransferView,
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

/// `GET /stock-transfers?page=&page_size=&q=&status=&item_id=&lot_id=&location_id=&date_from=&date_to=&sort=`
pub async fn list_stock_transfers_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockTransferView>,
    ValidQuery(query): ValidQuery<StockTransferListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_transfer_service.list(granted, query).await?,
    ))
}

/// `GET /stock-transfers/{id}` — phần đầu phiếu + các dòng.
pub async fn get_stock_transfer_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockTransferView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_transfer_service.get(granted, id).await?))
}

/// `POST /stock-transfers` → 201 (chi tiết phiếu). Dòng sai → 422 liệt kê từng dòng.
pub async fn create_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateStockTransferRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .stock_transfer_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /stock-transfers/{id}` — `{transferred_at?, reason?, notes?}`; chỉ phiếu nháp
/// (khác → 409).
pub async fn update_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateStockTransferRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

/// `DELETE /stock-transfers/{id}` — chỉ phiếu nháp → 204; đã ghi sổ → 409 (hãy huỷ).
pub async fn delete_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_transfer_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /stock-transfers/{id}/lines` → 201 (chi tiết phiếu). Chỉ phiếu nháp.
pub async fn add_stock_transfer_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<TransferLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_transfer_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `PATCH /stock-transfers/{id}/lines/{line_id}` → chi tiết phiếu.
pub async fn update_stock_transfer_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateTransferLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

/// `DELETE /stock-transfers/{id}/lines/{line_id}` → 204.
pub async fn delete_stock_transfer_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_transfer_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /stock-transfers/{id}/post` — DRAFT → POSTED: `TRANSFER_OUT` + `TRANSFER_IN`. Vị trí
/// đến không hợp trạng thái QC hiện tại của lô → 422; vị trí đi không đủ tồn → 409.
pub async fn post_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferPost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .post(granted, &actor, id)
            .await?,
    ))
}

/// `POST /stock-transfers/{id}/cancel` — `{reason}`; POSTED → CANCELLED (hàng về lại vị trí đi).
/// Hàng ở vị trí đến đã xuất / chuyển tiếp → 409.
pub async fn cancel_stock_transfer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockTransferPost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelStockDocRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_transfer_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
