use application::dto::{
    production::ReasonRequest,
    quality::{
        RevisionRequest,
        test_report::{CreateTestReportRequest, TestReportListQuery, UpdateTestReportRequest},
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{LotQc, StockView};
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

pub async fn list_test_reports_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<TestReportListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.test_report_service.list(granted, query).await?))
}

pub async fn get_test_report_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.test_report_service.get(granted, id).await?))
}

pub async fn release_check_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.test_report_service.release_check(granted, id).await?,
    ))
}

pub async fn create_test_report_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateTestReportRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .test_report_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_test_report_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateTestReportRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .test_report_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn submit_test_report_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .test_report_service
            .submit(granted, &actor, id)
            .await?,
    ))
}

pub async fn approve_test_report_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<RevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .test_report_service
            .approve(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reject_test_report_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .test_report_service
            .reject(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_test_report_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .test_report_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
