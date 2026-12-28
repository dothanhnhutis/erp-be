use application::dto::{
    line_order::ReorderLinesRequest,
    sales::{
        CreateSalesOrderRequest, ReasonRequest, RevisionRequest, SalesOrderListQuery,
        SoLineRequest, UpdateSalesOrderRequest, UpdateSoLineRequest,
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    SalesOrderConfirm, SalesOrderCreate, SalesOrderDelete, SalesOrderUpdate, SalesOrderView,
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

pub async fn list_sales_orders_handler(
    State(state): State<AppState>,
    Require(granted): Require<SalesOrderView>,
    ValidQuery(query): ValidQuery<SalesOrderListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.sales_order_service.list(granted, query).await?))
}

pub async fn export_sales_orders_handler(
    State(state): State<AppState>,
    Require(granted): Require<SalesOrderView>,
    ValidQuery(query): ValidQuery<SalesOrderListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state.sales_order_service.export(granted, query).await?,
    ))
}

pub async fn get_sales_order_handler(
    State(state): State<AppState>,
    Require(granted): Require<SalesOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.sales_order_service.get(granted, id).await?))
}

pub async fn create_sales_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateSalesOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .sales_order_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_sales_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateSalesOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .sales_order_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_sales_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .sales_order_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_sales_order_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<SoLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .sales_order_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn update_sales_order_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateSoLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .sales_order_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn delete_sales_order_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .sales_order_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_sales_order_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .sales_order_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn confirm_sales_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderConfirm>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<RevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .sales_order_service
            .confirm(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_sales_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderConfirm>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .sales_order_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn close_sales_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderConfirm>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .sales_order_service
            .close(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reopen_sales_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<SalesOrderConfirm>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .sales_order_service
            .reopen(granted, &actor, id)
            .await?,
    ))
}

pub async fn sales_order_availability_handler(
    State(state): State<AppState>,
    Require(granted): Require<SalesOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.sales_order_service.availability(granted, id).await?,
    ))
}
