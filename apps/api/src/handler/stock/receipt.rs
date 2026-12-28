use application::{
    dto::{
        goods_receipt::{
            CreateGoodsReceiptRequest, GoodsReceiptListQuery, GrLineRequest,
            UpdateGoodsReceiptRequest, UpdateGrLineRequest,
        },
        line_order::ReorderLinesRequest,
        stock::CancelStockDocRequest,
    },
    errors::AppError,
    media::coa::MAX_COA_BYTES,
    services::stock::receipt::INVOICE_FILE_TOO_LARGE,
};
use axum::{
    Json,
    extract::{Multipart, State},
    http::StatusCode,
    response::IntoResponse,
};
use domain::permissions::{
    GoodsReceiptCreate, GoodsReceiptDelete, GoodsReceiptPost, GoodsReceiptUpdate, GoodsReceiptView,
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

pub async fn list_goods_receipts_handler(
    State(state): State<AppState>,
    Require(granted): Require<GoodsReceiptView>,
    ValidQuery(query): ValidQuery<GoodsReceiptListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.goods_receipt_service.list(granted, query).await?,
    ))
}

pub async fn get_goods_receipt_handler(
    State(state): State<AppState>,
    Require(granted): Require<GoodsReceiptView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.goods_receipt_service.get(granted, id).await?))
}

pub async fn create_goods_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateGoodsReceiptRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .goods_receipt_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_goods_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateGoodsReceiptRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .goods_receipt_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn delete_goods_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .goods_receipt_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_goods_receipt_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<GrLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .goods_receipt_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

pub async fn update_goods_receipt_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateGrLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .goods_receipt_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

pub async fn delete_goods_receipt_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .goods_receipt_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_goods_receipt_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReorderLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .goods_receipt_service
            .reorder_lines(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn post_goods_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptPost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .goods_receipt_service
            .post(granted, &actor, id)
            .await?,
    ))
}

pub async fn cancel_goods_receipt_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptPost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelStockDocRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .goods_receipt_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn upload_invoice_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let upload = read_upload(&mut multipart, MAX_COA_BYTES, INVOICE_FILE_TOO_LARGE).await?;
    if !upload.fields.is_empty() {
        return Err(
            AppError::Validation("Upload file hoá đơn chỉ nhận field `file`".into()).into(),
        );
    }
    Ok(Json(
        state
            .goods_receipt_service
            .upload_invoice_file(granted, &actor, id, upload.file_name, upload.bytes)
            .await?,
    ))
}

pub async fn remove_invoice_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .goods_receipt_service
            .remove_invoice_file(granted, &actor, id)
            .await?,
    ))
}

pub async fn download_invoice_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .goods_receipt_service
            .download_invoice_file(granted, &actor, id)
            .await?,
    ))
}
