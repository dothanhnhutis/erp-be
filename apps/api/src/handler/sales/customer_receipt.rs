use application::dto::{
    customer_receipt::{
        CreateCustomerReceiptRequest, CustomerReceiptListQuery, CustomerStatementQuery,
        ReceivableInvoiceQuery, ReceivableSummaryQuery, UpdateCustomerReceiptRequest,
    },
    vendor_payment::{AllocationsRequest, PaymentReasonRequest, PaymentRevisionRequest},
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    CustomerReceiptApprove, CustomerReceiptCreate, CustomerReceiptDelete, CustomerReceiptUpdate,
    CustomerReceiptView,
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

pub async fn list_customer_receipts_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReceiptView>,
    ValidQuery(query): ValidQuery<CustomerReceiptListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.customer_receipt_service.list(granted, query).await?,
    ))
}

pub async fn get_customer_receipt_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReceiptView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.customer_receipt_service.get(granted, id).await?))
}

pub async fn create_customer_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateCustomerReceiptRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .customer_receipt_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn delete_customer_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .customer_receipt_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn update_customer_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCustomerReceiptRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_receipt_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn replace_receipt_allocations_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AllocationsRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_receipt_service
            .replace_allocations(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn add_receipt_allocations_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AllocationsRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_receipt_service
            .add_allocations(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn submit_customer_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PaymentRevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_receipt_service
            .submit(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn approve_customer_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PaymentRevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_receipt_service
            .approve(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reject_customer_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PaymentReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_receipt_service
            .reject(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_customer_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<CustomerReceiptApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PaymentReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .customer_receipt_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn receivable_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReceiptView>,
    ValidQuery(query): ValidQuery<ReceivableSummaryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.receivable_service.summary(granted, query).await?,
    ))
}

pub async fn receivable_invoices_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReceiptView>,
    ValidQuery(query): ValidQuery<ReceivableInvoiceQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.receivable_service.invoices(granted, query).await?,
    ))
}

pub async fn export_receivable_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReceiptView>,
    ValidQuery(query): ValidQuery<ReceivableSummaryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .receivable_service
            .export_summary(granted, query)
            .await?,
    ))
}

pub async fn export_receivable_invoices_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReceiptView>,
    ValidQuery(query): ValidQuery<ReceivableInvoiceQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .receivable_service
            .export_invoices(granted, query)
            .await?,
    ))
}

pub async fn customer_statement_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReceiptView>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<CustomerStatementQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .receivable_service
            .statement(granted, id, query)
            .await?,
    ))
}

pub async fn export_customer_statement_handler(
    State(state): State<AppState>,
    Require(granted): Require<CustomerReceiptView>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<CustomerStatementQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .receivable_service
            .export_statement(granted, id, query)
            .await?,
    ))
}
