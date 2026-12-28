use application::dto::{
    line_order::ReorderLinesRequest,
    purchasing::{
        CancelPurchaseOrderRequest, ClosePurchaseOrderRequest, CreatePurchaseOrderRequest,
        PoLineRequest, PurchaseOrderListQuery, UpdatePoLineRequest, UpdatePurchaseOrderRequest,
    },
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
    helpers::excel::Excel,
    state::AppState,
};

pub async fn list_purchase_orders_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidQuery(query): ValidQuery<PurchaseOrderListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.purchase_order_service.list(granted, query).await?,
    ))
}

pub async fn export_purchase_orders_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidQuery(query): ValidQuery<PurchaseOrderListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state.purchase_order_service.export(granted, query).await?,
    ))
}

pub async fn get_purchase_order_handler(
    State(state): State<AppState>,
    Require(granted): Require<PurchaseOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.purchase_order_service.get(granted, id).await?))
}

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

pub async fn reorder_purchase_order_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .purchase_order_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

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

pub async fn close_purchase_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderConfirm>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ClosePurchaseOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .purchase_order_service
            .close(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reopen_purchase_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<PurchaseOrderConfirm>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .purchase_order_service
            .reopen(granted, &actor, id)
            .await?,
    ))
}
