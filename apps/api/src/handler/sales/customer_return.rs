use application::dto::{
    customer_return::{
        CreateCustomerReturnRequest, CustomerReturnLineRequest, CustomerReturnListQuery,
        ReturnDecisionRequest, ReturnableQuery, UpdateCustomerReturnLineRequest,
        UpdateCustomerReturnRequest,
    },
    line_order::ReorderLinesRequest,
    sales::{ReasonRequest, RevisionRequest},
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    CustomerReturnCreate, CustomerReturnDelete, CustomerReturnPost, CustomerReturnUpdate,
    CustomerReturnView, LotQc,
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

pub async fn list_customer_returns_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReturnView>,
    ValidQuery(query): ValidQuery<CustomerReturnListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.customer_return_service.list(granted, query).await?,
    ))
}

pub async fn returnable_lines_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReturnView>,
    ValidQuery(query): ValidQuery<ReturnableQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_return_service
            .returnable(granted, query)
            .await?,
    ))
}

pub async fn get_customer_return_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReturnView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.customer_return_service.get(granted, id).await?))
}

pub async fn create_customer_return_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateCustomerReturnRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .customer_return_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_customer_return_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCustomerReturnRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_return_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_customer_return_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .customer_return_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_customer_return_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CustomerReturnLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .customer_return_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn update_customer_return_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCustomerReturnLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_return_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn delete_customer_return_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .customer_return_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_customer_return_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_return_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn decide_customer_return_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReturnDecisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_return_service
            .decide(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn post_customer_return_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnPost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<RevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_return_service
            .post(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_customer_return_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReturnPost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_return_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}
