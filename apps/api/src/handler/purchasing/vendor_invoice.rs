//! Hoá đơn NCC + dòng + gửi ghi sổ / duyệt / trả lại / huỷ + đối chiếu + file; hàng đã nhận chưa
//! có hoá đơn; điều chỉnh giá vốn lô. Thứ tự extractor: `Require<P>` trước path/query/body →
//! thiếu quyền nhận 403 trước 400/422; `Multipart` đọc body nên luôn đứng cuối.

use application::{
    dto::vendor_invoice::{
        CostAdjustmentListQuery, CreateVendorInvoiceRequest, InvoiceLineRequest,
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

/// `GET /vendor-invoices?page=&page_size=&q=&status=&match_status=&vendor_id=&gr_id=&item_id=&date_from=&date_to=&sort=`
pub async fn list_vendor_invoices_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorInvoiceView>,
    ValidQuery(query): ValidQuery<VendorInvoiceListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.vendor_invoice_service.list(granted, query).await?,
    ))
}

/// `GET /vendor-invoices/{id}` — phần đầu + các dòng.
pub async fn get_vendor_invoice_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorInvoiceView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_invoice_service.get(granted, id).await?))
}

/// `GET /vendor-invoices/{id}/match` — PO – phiếu nhập – hoá đơn đặt cạnh nhau (mọi trạng thái).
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

/// `POST /vendor-invoices` → 201. `gr_ids` → điền sẵn phần chưa lập hoá đơn của các phiếu nhập.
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

/// `PATCH /vendor-invoices/{id}` — nháp: mọi trường; chờ duyệt / đã ghi sổ: ngày nhận, hạn
/// thanh toán, ghi chú.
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

/// `DELETE /vendor-invoices/{id}` — chỉ nháp → 204.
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

/// `POST /vendor-invoices/{id}/lines` → 201 (chi tiết hoá đơn). Chỉ nháp.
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

/// `PATCH /vendor-invoices/{id}/lines/{line_id}`.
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

/// `DELETE /vendor-invoices/{id}/lines/{line_id}` → 204.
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

/// `POST /vendor-invoices/{id}/post` — gửi ghi sổ: khớp → POSTED (điều chỉnh giá vốn); lệch →
/// PENDING_APPROVAL (hoặc POSTED nếu người gửi có quyền duyệt và khác người lập). Vi phạm luật
/// cứng → 409.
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

/// `POST /vendor-invoices/{id}/approve` — PENDING_APPROVAL → POSTED (người duyệt khác người lập).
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

/// `POST /vendor-invoices/{id}/reject` — `{reason}`; PENDING_APPROVAL → DRAFT.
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

/// `POST /vendor-invoices/{id}/cancel` — `{reason}`; POSTED → CANCELLED (điều chỉnh giá ngược).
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

/// `PUT /vendor-invoices/{id}/invoice-file` — multipart, field `file` (PDF hoặc ảnh JPG / PNG /
/// WebP, tối đa 20 MB). Ảnh được mã hoá lại JPEG. File cũ (nếu có) bị thay.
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

/// `PUT /vendor-invoices/{id}/xml-file` — multipart, field `file` (XML hoá đơn điện tử, UTF-8,
/// tối đa 5 MB, không có DOCTYPE / ENTITY).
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

/// `DELETE /vendor-invoices/{id}/invoice-file` → hoá đơn sau khi gỡ.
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

/// `DELETE /vendor-invoices/{id}/xml-file` → hoá đơn sau khi gỡ.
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

/// `GET /vendor-invoices/{id}/invoice-file` → `{url, expires_at}`: link tải 5 phút.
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

/// `GET /vendor-invoices/{id}/xml-file` → `{url, expires_at}` (tải về, không mở trong trình duyệt).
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

/// `GET /goods-receipts/uninvoiced?page=&page_size=&vendor_id=&gr_id=&q=` — dòng phiếu nhập theo
/// PO còn lượng chưa lập hoá đơn.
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

/// `GET /cost-adjustments?page=&page_size=&lot_id=&item_id=&invoice_id=&vendor_id=&date_from=&date_to=`
pub async fn list_cost_adjustments_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<CostAdjustmentListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_cost_service.list(granted, query).await?))
}

/// `GET /cost-adjustments/{id}` — kèm các chứng từ đã lấy hàng ra khỏi lô trước lần điều chỉnh.
pub async fn get_cost_adjustment_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_cost_service.get(granted, id).await?))
}
