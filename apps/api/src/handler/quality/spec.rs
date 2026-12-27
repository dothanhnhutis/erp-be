use application::dto::{
    production::ReasonRequest,
    quality::{
        RevisionRequest,
        spec::{CreateSpecRequest, SpecListQuery, UpdateSpecRequest},
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{ItemView, LotQc};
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

pub async fn list_item_specs_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidQuery(query): ValidQuery<SpecListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.spec_service.list(granted, query).await?))
}

pub async fn get_item_spec_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.spec_service.get(granted, id).await?))
}

pub async fn create_item_spec_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateSpecRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.spec_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_item_spec_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateSpecRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.spec_service.update(granted, &actor, id, body).await?,
    ))
}

pub async fn copy_item_spec_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.spec_service.copy(granted, &actor, id).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn delete_item_spec_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.spec_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn submit_item_spec_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.spec_service.submit(granted, &actor, id).await?))
}

pub async fn approve_item_spec_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<RevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .spec_service
            .approve(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reject_item_spec_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.spec_service.reject(granted, &actor, id, body).await?,
    ))
}

pub async fn obsolete_item_spec_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .spec_service
            .obsolete(granted, &actor, id, body)
            .await?,
    ))
}
