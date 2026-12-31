use application::dto::line_order::ReorderLinesRequest;
use application::{
    dto::vendor_invoice::{
        ApplyXmlRequest, CostAdjustmentListQuery, CreateVendorInvoiceRequest, InvoiceLineRequest,
        InvoiceReasonRequest, UninvoicedQuery, UpdateInvoiceLineRequest,
        UpdateVendorInvoiceRequest, VendorInvoiceListQuery,
    },
    errors::AppError,
    media::{coa::MAX_COA_BYTES, xml::MAX_XML_BYTES},
    services::purchasing::vendor_invoice::INVOICE_FILE_TOO_LARGE,
};
use axum::{
    Json,
    extract::{Multipart, State},
    http::StatusCode,
    response::IntoResponse,
};
use domain::{
    permissions::{
        StockView, VendorInvoiceApprove, VendorInvoiceCreate, VendorInvoiceDelete,
        VendorInvoicePost, VendorInvoiceUpdate, VendorInvoiceView,
    },
    repositories::vendor_invoice::InvoiceFileKind,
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
    handler::upload::read_upload,
    state::AppState,
};

const XML_FILE_TOO_LARGE: &str = "File XML tối đa 5 MB";

pub async fn list_vendor_invoices_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorInvoiceView>,
    ValidQuery(query): ValidQuery<VendorInvoiceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.vendor_invoice_service.list(granted, query).await?,
    ))
}

pub async fn get_vendor_invoice_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorInvoiceView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_invoice_service.get(granted, id).await?))
}

pub async fn match_vendor_invoice_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorInvoiceView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .match_lines(granted, id)
            .await?,
    ))
}

pub async fn create_vendor_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateVendorInvoiceRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .vendor_invoice_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_vendor_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateVendorInvoiceRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_vendor_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .vendor_invoice_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_vendor_invoice_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<InvoiceLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .vendor_invoice_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn update_vendor_invoice_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateInvoiceLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn delete_vendor_invoice_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .vendor_invoice_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_vendor_invoice_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn apply_vendor_invoice_xml_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ApplyXmlRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .apply_xml(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn post_vendor_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoicePost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .submit(granted, &actor, id)
            .await?,
    ))
}

pub async fn approve_vendor_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceApprove>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .approve(granted, &actor, id)
            .await?,
    ))
}

pub async fn reject_vendor_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<InvoiceReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .reject(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn cancel_vendor_invoice_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoicePost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<InvoiceReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}

async fn upload(
    state: AppState,
    actor: &application::authz::Actor,
    granted: application::authz::Granted<VendorInvoiceUpdate>,
    id: Uuid,
    kind: InvoiceFileKind,
    multipart: &mut Multipart,
) -> Result<Json<application::dto::vendor_invoice::VendorInvoiceDetailResponse>, ApiError> {
    let upload = match kind {
        InvoiceFileKind::Document => {
            read_upload(multipart, MAX_COA_BYTES, INVOICE_FILE_TOO_LARGE).await?
        }
        InvoiceFileKind::Xml => read_upload(multipart, MAX_XML_BYTES, XML_FILE_TOO_LARGE).await?,
    };
    if !upload.fields.is_empty() {
        return Err(
            AppError::Validation("Upload file hoá đơn chỉ nhận field `file`".into()).into(),
        );
    }
    Ok(Json(
        state
            .vendor_invoice_service
            .upload_file(granted, actor, id, kind, upload.file_name, upload.bytes)
            .await?,
    ))
}

pub async fn upload_vendor_invoice_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    upload(
        state,
        &actor,
        granted,
        id,
        InvoiceFileKind::Document,
        &mut multipart,
    )
    .await
}

pub async fn upload_vendor_invoice_xml_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    upload(
        state,
        &actor,
        granted,
        id,
        InvoiceFileKind::Xml,
        &mut multipart,
    )
    .await
}

pub async fn remove_vendor_invoice_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .remove_file(granted, &actor, id, InvoiceFileKind::Document)
            .await?,
    ))
}

pub async fn remove_vendor_invoice_xml_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .remove_file(granted, &actor, id, InvoiceFileKind::Xml)
            .await?,
    ))
}

pub async fn download_vendor_invoice_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .download_file(granted, &actor, id, InvoiceFileKind::Document)
            .await?,
    ))
}

pub async fn download_vendor_invoice_xml_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorInvoiceView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .download_file(granted, &actor, id, InvoiceFileKind::Xml)
            .await?,
    ))
}

pub async fn uninvoiced_receipts_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorInvoiceView>,
    ValidQuery(query): ValidQuery<UninvoicedQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_invoice_service
            .uninvoiced(granted, query)
            .await?,
    ))
}

pub async fn list_cost_adjustments_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<CostAdjustmentListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_cost_service.list(granted, query).await?))
}

pub async fn get_cost_adjustment_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_cost_service.get(granted, id).await?))
}
