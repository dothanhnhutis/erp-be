use application::dto::{
    customer_invoice::{
        CreateCustomerInvoiceRequest, CreditableQuery, CustomerInvoiceLineRequest,
        CustomerInvoiceListQuery, InvoiceableQuery, SettleCreditNoteRequest,
        UpdateCustomerInvoiceLineRequest, UpdateCustomerInvoiceRequest,
    },
    line_order::ReorderLinesRequest,
    sales::{ReasonRequest, RevisionRequest},
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    CustomerInvoiceCreate, CustomerInvoiceDelete, CustomerInvoicePost, CustomerInvoiceUpdate,
    CustomerInvoiceView,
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
    helpers::excel::Excel,
    state::AppState,
};

pub async fn list_customer_invoices_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerInvoiceView>,
    ValidQuery(query): ValidQuery<CustomerInvoiceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.customer_invoice_service.list(granted, query).await?,
    ))
}

pub async fn export_customer_invoices_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerInvoiceView>,
    ValidQuery(query): ValidQuery<CustomerInvoiceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .customer_invoice_service
            .export(granted, query)
            .await?,
    ))
}

pub async fn invoiceable_lines_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerInvoiceView>,
    ValidQuery(query): ValidQuery<InvoiceableQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_invoice_service
            .invoiceable(granted, query)
            .await?,
    ))
}

pub async fn creditable_lines_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerInvoiceView>,
    ValidQuery(query): ValidQuery<CreditableQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_invoice_service
            .creditable(granted, query)
            .await?,
    ))
}

pub async fn get_customer_invoice_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerInvoiceView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.customer_invoice_service.get(granted, id).await?))
}

pub async fn create_customer_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoiceCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateCustomerInvoiceRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .customer_invoice_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_customer_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCustomerInvoiceRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_invoice_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_customer_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoiceDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .customer_invoice_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_customer_invoice_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CustomerInvoiceLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .customer_invoice_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn update_customer_invoice_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoiceUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCustomerInvoiceLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_invoice_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn delete_customer_invoice_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoiceUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .customer_invoice_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_customer_invoice_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_invoice_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn post_customer_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoicePost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<RevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_invoice_service
            .post(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_customer_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoicePost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_invoice_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn settle_credit_note_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerInvoicePost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<SettleCreditNoteRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_invoice_service
            .settle(granted, &actor, id, body)
            .await?,
    ))
}
