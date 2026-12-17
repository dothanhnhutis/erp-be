use application::dto::vendor_payment::{
    AllocationsRequest, CreateVendorPaymentRequest, PayableInvoiceQuery, PayableSummaryQuery,
    PaymentReasonRequest, PaymentRevisionRequest, UpdateVendorPaymentRequest,
    VendorPaymentListQuery,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    VendorPaymentApprove, VendorPaymentCreate, VendorPaymentDelete, VendorPaymentUpdate,
    VendorPaymentView,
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

pub async fn list_vendor_payments_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorPaymentView>,
    ValidQuery(query): ValidQuery<VendorPaymentListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.vendor_payment_service.list(granted, query).await?,
    ))
}

pub async fn get_vendor_payment_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorPaymentView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_payment_service.get(granted, id).await?))
}

pub async fn invoice_payments_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorPaymentView>,
    ValidPath(invoice_id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_payment_service
            .for_invoice(granted, invoice_id)
            .await?,
    ))
}

pub async fn create_vendor_payment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateVendorPaymentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .vendor_payment_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn delete_vendor_payment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .vendor_payment_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn update_vendor_payment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateVendorPaymentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_payment_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn replace_payment_allocations_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AllocationsRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_payment_service
            .replace_allocations(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn add_payment_allocations_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AllocationsRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_payment_service
            .add_allocations(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn submit_vendor_payment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PaymentRevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_payment_service
            .submit(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn approve_vendor_payment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PaymentRevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_payment_service
            .approve(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reject_vendor_payment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PaymentReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_payment_service
            .reject(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_vendor_payment_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorPaymentApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<PaymentReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_payment_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn payable_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorPaymentView>,
    ValidQuery(query): ValidQuery<PayableSummaryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.payable_service.summary(granted, query).await?))
}

pub async fn payable_invoices_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorPaymentView>,
    ValidQuery(query): ValidQuery<PayableInvoiceQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.payable_service.invoices(granted, query).await?))
}

pub async fn export_payable_summary_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorPaymentView>,
    ValidQuery(query): ValidQuery<PayableSummaryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state.payable_service.export_summary(granted, query).await?,
    ))
}

pub async fn export_payable_invoices_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorPaymentView>,
    ValidQuery(query): ValidQuery<PayableInvoiceQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .payable_service
            .export_invoices(granted, query)
            .await?,
    ))
}
