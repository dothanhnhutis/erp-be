use application::dto::production_plan::{
    ConfirmPlanRequest, PlanListQuery, PlanPurchaseRequest, PlanRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{ProductionOrderCreate, ProductionOrderView, PurchaseOrderCreate};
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

pub async fn list_production_plans_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidQuery(query): ValidQuery<PlanListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.production_plan_service.list(granted, query).await?,
    ))
}

pub async fn get_production_plan_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.production_plan_service.get(granted, id).await?))
}

pub async fn production_plan_requirements_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_plan_service
            .requirements(granted, id)
            .await?,
    ))
}

pub async fn export_production_plan_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state.production_plan_service.export(granted, id).await?,
    ))
}

pub async fn create_production_plan_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<PlanRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .production_plan_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_production_plan_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderCreate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PlanRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_plan_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_production_plan_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderCreate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .production_plan_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn confirm_production_plan_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderCreate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ConfirmPlanRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_plan_service
            .confirm(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_production_plan_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderCreate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .production_plan_service
            .cancel(granted, &actor, id)
            .await?,
    ))
}

pub async fn create_plan_purchase_orders_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderCreate>,
    Require(purchase): Require<PurchaseOrderCreate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PlanPurchaseRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .production_plan_service
        .create_purchase_orders(granted, purchase, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}
