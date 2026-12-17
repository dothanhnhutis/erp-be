use application::dto::sales::{
    CreateCustomerAddressRequest, CreateCustomerRequest, CustomerListQuery,
    UpdateCustomerAddressRequest, UpdateCustomerRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{CustomerCreate, CustomerDelete, CustomerUpdate, CustomerView};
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

pub async fn list_customers_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerView>,
    ValidQuery(query): ValidQuery<CustomerListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.customer_service.list(granted, query).await?))
}

pub async fn get_customer_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.customer_service.get(granted, id).await?))
}

pub async fn create_customer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateCustomerRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.customer_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_customer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCustomerRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_customer_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.customer_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_customer_addresses_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.customer_service.list_addresses(granted, id).await?,
    ))
}

pub async fn add_customer_address_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateCustomerAddressRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .customer_service
        .add_address(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_customer_address_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerUpdate>,
    ValidPath((id, address_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCustomerAddressRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_service
            .update_address(granted, &actor, id, address_id, body)
            .await?,
    ))
}

pub async fn delete_customer_address_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerUpdate>,
    ValidPath((id, address_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .customer_service
        .delete_address(granted, &actor, id, address_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
