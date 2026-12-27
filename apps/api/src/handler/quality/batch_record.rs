use application::dto::{
    production::ReasonRequest,
    quality::{
        RevisionRequest,
        batch_record::{
            BatchRecordListQuery, CheckStepRequest, CreateBatchRecordRequest, RecordStepRequest,
            ReplaceStepsRequest, StepPlanRequest, UpdateBatchRecordRequest,
        },
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{BomUpdate, BomView, LotQc, ProductionOrderUpdate, ProductionOrderView};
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

pub async fn get_bom_steps_handler(
    State(state): State<AppState>,
    Require(granted): Require<BomView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.batch_record_service.plan(granted, id).await?))
}

pub async fn replace_bom_steps_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReplaceStepsRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .replace_plan(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn list_batch_records_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidQuery(query): ValidQuery<BatchRecordListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.batch_record_service.list(granted, query).await?))
}

pub async fn get_batch_record_handler(
    State(state): State<AppState>,
    Require(granted): Require<ProductionOrderView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.batch_record_service.get(granted, id).await?))
}

pub async fn create_batch_record_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateBatchRecordRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .batch_record_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_batch_record_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateBatchRecordRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn add_batch_step_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<StepPlanRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .add_step(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn remove_batch_step_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidPath((id, step_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .remove_step(granted, &actor, id, step_id)
            .await?,
    ))
}

pub async fn record_batch_step_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidPath((id, step_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<RecordStepRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .record_step(granted, &actor, id, step_id, body)
            .await?,
    ))
}

pub async fn check_batch_step_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    _: RequireAny<ProductionOrderUpdate, LotQc>,
    ValidPath((id, step_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<CheckStepRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .check_step(&actor, id, step_id, body)
            .await?,
    ))
}

pub async fn submit_batch_record_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ProductionOrderUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .submit(granted, &actor, id)
            .await?,
    ))
}

pub async fn approve_batch_record_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<RevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .approve(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reject_batch_record_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .batch_record_service
            .reject(granted, &actor, id, body)
            .await?,
    ))
}
