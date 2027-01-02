use application::dto::weighing::{AbortOrderRequest, WeighRequest};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{ProductionOrderRelease, ProductionOrderView, StockIssueWeigh};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

pub async fn get_weighing_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.weighing_service.get(granted, id).await?))
}

pub async fn add_weighing_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueWeigh>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<WeighRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let outcome = state
        .weighing_service
        .weigh(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(outcome)))
}

pub async fn undo_weighing_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueWeigh>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .weighing_service
            .undo(granted, &actor, id, line_id)
            .await?,
    ))
}

pub async fn close_weighing_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueWeigh>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.weighing_service.close(granted, &actor, id).await?,
    ))
}

pub async fn abort_production_order_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderRelease>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AbortOrderRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .weighing_service
            .abort(granted, &actor, id, body)
            .await?,
    ))
}
