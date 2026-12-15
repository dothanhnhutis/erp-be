use application::dto::production::{
    CompleteProductionOrderRequest, CompletionDefaultsQuery, CreateProductionOrderRequest,
    ProductionOrderListQuery, ProductionReturnRequest, ReasonRequest, ReserveRequest,
    UpdateProductionOrderRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    ProductionOrderComplete, ProductionOrderCreate, ProductionOrderDelete, ProductionOrderRelease,
    ProductionOrderUpdate, ProductionOrderView,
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

pub async fn list_production_orders_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidQuery(query): ValidQuery<ProductionOrderListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.production_order_service.list(granted, query).await?,
    ))
}

pub async fn get_production_order_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.production_order_service.get(granted, id).await?))
}

pub async fn production_order_materials_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .materials(granted, id)
            .await?,
    ))
}

pub async fn production_order_completion_defaults_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderComplete>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<CompletionDefaultsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .completion_defaults(granted, id, query)
            .await?,
    ))
}

pub async fn create_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateProductionOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .production_order_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateProductionOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .production_order_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn release_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderRelease>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReserveRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .release(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reserve_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderRelease>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReserveRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .reserve(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn unreserve_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderRelease>,
    ValidPath((id, reservation_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .unreserve(granted, &actor, id, reservation_id)
            .await?,
    ))
}

pub async fn create_production_return_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ProductionReturnRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .production_order_service
        .create_return(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn cancel_production_return_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidPath((id, return_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .cancel_return(granted, &actor, id, return_id, body)
            .await?,
    ))
}

pub async fn complete_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderComplete>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CompleteProductionOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .complete(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderRelease>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_order_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
