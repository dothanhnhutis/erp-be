//! Phiếu mua hàng + dòng. Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền
//! nhận 403 trước 400/422.

use application::dto::purchasing::{
    CancelPurchaseOrderRequest, CreatePurchaseOrderRequest, PoLineRequest, PurchaseOrderListQuery,
    UpdatePoLineRequest, UpdatePurchaseOrderRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    PurchaseOrderConfirm, PurchaseOrderCreate, PurchaseOrderDelete, PurchaseOrderUpdate,
    PurchaseOrderView,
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

/// `GET /purchase-orders?page=&page_size=&q=&vendor_id=&status=&item_id=&order_date_from=&order_date_to=&sort=`
pub async fn list_purchase_orders_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidQuery(query): ValidQuery<PurchaseOrderListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.purchase_order_service.list(granted, query).await?,
    ))
}

/// `GET /purchase-orders/{id}` — phần đầu phiếu + các dòng.
pub async fn get_purchase_order_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.purchase_order_service.get(granted, id).await?))
}

/// `POST /purchase-orders` → 201 (chi tiết phiếu). Dòng sai → 422 liệt kê từng dòng.
pub async fn create_purchase_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreatePurchaseOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .purchase_order_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /purchase-orders/{id}` — nháp: mọi trường phần đầu; đã xác nhận: chỉ
/// `expected_delivery_date`, `notes`; trạng thái khác → 409.
pub async fn update_purchase_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdatePurchaseOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .purchase_order_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

/// `DELETE /purchase-orders/{id}` — chỉ phiếu nháp → 204; đã xác nhận → 409 (hãy huỷ).
pub async fn delete_purchase_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .purchase_order_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /purchase-orders/{id}/lines` → 201 (chi tiết phiếu). Chỉ phiếu nháp.
pub async fn add_purchase_order_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PoLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .purchase_order_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `PATCH /purchase-orders/{id}/lines/{line_id}` — `{uom_id?, ordered_qty?, unit_price?,
/// vat_rate_pct?, notes?}` → chi tiết phiếu.
pub async fn update_purchase_order_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdatePoLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .purchase_order_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

/// `DELETE /purchase-orders/{id}/lines/{line_id}` → 204.
pub async fn delete_purchase_order_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .purchase_order_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /purchase-orders/{id}/confirm` — DRAFT → CONFIRMED.
pub async fn confirm_purchase_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderConfirm>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .purchase_order_service
            .confirm(granted, &actor, id)
            .await?,
    ))
}

/// `POST /purchase-orders/{id}/cancel` — `{reason}`; nháp / đã xác nhận (chưa nhận hàng) → CANCELLED.
pub async fn cancel_purchase_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderConfirm>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelPurchaseOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .purchase_order_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
