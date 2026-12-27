use application::dto::quality::{
    case::UpdateCaseRequest,
    equipment::{EquipmentListQuery, EquipmentLogListQuery, EquipmentLogRequest, EquipmentRequest},
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{LotQc, ProductionOrderView, StockView};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require, RequireAny},
        query::ValidQuery,
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

type Viewer = RequireAny<StockView, ProductionOrderView>;

pub async fn list_equipment_handler(
    State(state): State<AppState>,
    _: Viewer,
    ValidQuery(query): ValidQuery<EquipmentListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.equipment_service.list(query).await?))
}

pub async fn get_equipment_handler(
    State(state): State<AppState>,
    _: Viewer,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.equipment_service.get(id).await?))
}

pub async fn create_equipment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidatedBodyJson(body): ValidatedBodyJson<EquipmentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .equipment_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_equipment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCaseRequest<EquipmentRequest>>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .equipment_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn list_equipment_logs_handler(
    State(state): State<AppState>,
    _: Viewer,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<EquipmentLogListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.equipment_service.logs(id, query).await?))
}

pub async fn add_equipment_log_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<EquipmentLogRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let saved = state.equipment_service.add_log(&actor, id, body).await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

pub async fn check_equipment_log_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidPath((id, log_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .equipment_service
            .check_log(&actor, id, log_id)
            .await?,
    ))
}
