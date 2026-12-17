use application::services::production::dossier::ZIP_MIME;
use axum::{Json, body::Body, extract::State, http::header, response::IntoResponse};
use domain::permissions::{GoodsReceiptView, ProductionOrderView, StockView, VendorInvoiceView};
use tokio::fs::File;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use application::media::content_disposition;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
    },
    state::AppState,
};

const STREAM_CHUNK_BYTES: usize = 64 * 1024;

pub async fn get_dossier_handler(
    State(state): State<AppState>,
    Require(order): Require<ProductionOrderView>,
    Require(stock): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.dossier_service.get((order, stock), id).await?))
}

pub async fn download_dossier_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(order): Require<ProductionOrderView>,
    Require(stock): Require<StockView>,
    Require(receipt): Require<GoodsReceiptView>,
    Require(invoice): Require<VendorInvoiceView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    let zip = state
        .dossier_service
        .download((order, stock, receipt, invoice), &actor, id)
        .await?;
    let body = Body::from_stream(ReaderStream::with_capacity(
        File::from_std(zip.file),
        STREAM_CHUNK_BYTES,
    ));
    Ok((
        [
            (header::CONTENT_TYPE, ZIP_MIME.to_owned()),
            (header::CONTENT_LENGTH, zip.size_bytes.to_string()),
            (
                header::CONTENT_DISPOSITION,
                content_disposition(false, &zip.file_name),
            ),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        body,
    ))
}
