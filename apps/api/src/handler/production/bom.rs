use application::dto::production::{
    ApproveBomRequest, BomContentRequest, BomListQuery, CopyBomRequest, CreateBomRequest,
    ReasonRequest, UpdateBomRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{BomApprove, BomCreate, BomDelete, BomUpdate, BomView};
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

pub async fn list_boms_handler(
    State(state): State<AppState>,
    Require(granted): Require<BomView>,
    ValidQuery(query): ValidQuery<BomListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.list(granted, query).await?))
}

pub async fn get_bom_handler(
    State(state): State<AppState>,
    Require(granted): Require<BomView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.get(granted, id).await?))
}

pub async fn create_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateBomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.bom_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateBomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.bom_service.update(granted, &actor, id, body).await?,
    ))
}

pub async fn replace_bom_content_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<BomContentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .bom_service
            .replace_content(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.bom_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn submit_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.submit(granted, &actor, id).await?))
}

pub async fn approve_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ApproveBomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.bom_service.approve(granted, &actor, id, body).await?,
    ))
}

pub async fn reject_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.bom_service.reject(granted, &actor, id, body).await?,
    ))
}

pub async fn obsolete_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomApprove>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.obsolete(granted, &actor, id).await?))
}

pub async fn copy_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomCreate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CopyBomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.bom_service.copy(granted, &actor, id, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}
