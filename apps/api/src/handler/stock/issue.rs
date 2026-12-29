use application::dto::{
    line_order::ReorderLinesRequest,
    stock::CancelStockDocRequest,
    stock_issue::{
        AddIssueLinesRequest, AllowExpiredLineRequest, CreateStockIssueRequest, IssueLineRequest,
        PickSuggestionRequest, StockIssueListQuery, UpdateIssueLineRequest,
        UpdateStockIssueRequest, WeighIssueLineRequest,
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    BomApprove, LotExpiredUse, StockIssueCreate, StockIssueDelete, StockIssuePost,
    StockIssueUpdate, StockIssueView, StockIssueWeigh, StockView,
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

pub async fn list_stock_issues_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockIssueView>,
    ValidQuery(query): ValidQuery<StockIssueListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_issue_service.list(granted, query).await?))
}

pub async fn get_stock_issue_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockIssueView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_issue_service.get(granted, id).await?))
}

pub async fn create_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateStockIssueRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .stock_issue_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateStockIssueRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_issue_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<IssueLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_issue_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn add_stock_issue_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AddIssueLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_issue_service
        .add_lines(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn weigh_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueWeigh>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<WeighIssueLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .weigh_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn update_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateIssueLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn delete_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_issue_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_stock_issue_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn verify_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueWeigh>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .verify_line(granted, &actor, id, line_id)
            .await?,
    ))
}

pub async fn allow_expired_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotExpiredUse>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<AllowExpiredLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .allow_expired_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn allow_substitute_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomApprove>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .allow_substitute_line(granted, &actor, id, line_id)
            .await?,
    ))
}

pub async fn post_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssuePost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_issue_service.post(granted, &actor, id).await?,
    ))
}

pub async fn cancel_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssuePost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelStockDocRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn pick_suggestions_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidatedBodyJson(body): ValidatedBodyJson<PickSuggestionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_issue_service.suggest(granted, body).await?,
    ))
}
