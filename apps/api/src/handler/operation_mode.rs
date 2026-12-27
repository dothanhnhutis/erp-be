use application::dto::operation_mode::ChangeOperationModeRequest;
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::OperationModeChange;

use crate::{
    errors::ApiError,
    extractors::{
        permission::{CurrentActor, Require},
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

pub async fn get_operation_mode_handler(
    State(state): State<AppState>,
    CurrentActor(_): CurrentActor,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.operation_mode_service.current().await?))
}

pub async fn operation_mode_overview_handler(
    State(state): State<AppState>,
    Require(granted): Require<OperationModeChange>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.operation_mode_service.overview(granted).await?))
}

pub async fn change_operation_mode_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<OperationModeChange>,
    ValidatedBodyJson(body): ValidatedBodyJson<ChangeOperationModeRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .operation_mode_service
            .change(granted, &actor, body)
            .await?,
    ))
}
