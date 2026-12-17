use application::dto::material_receipt::{MaterialReceiptQuery, SaveSignersRequest};
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::{GoodsReceiptPost, GoodsReceiptView};

use crate::{
    errors::ApiError,
    extractors::{
        permission::{CurrentActor, Require},
        query::ValidQuery,
        validate::ValidatedBodyJson,
    },
    helpers::excel::{Excel, Word},
    state::AppState,
};

pub async fn material_receipts_handler(
    State(state): State<AppState>,
    Require(granted): Require<GoodsReceiptView>,
    ValidQuery(query): ValidQuery<MaterialReceiptQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .material_receipt_service
            .report(granted, query.month)
            .await?,
    ))
}

pub async fn material_receipts_docx_handler(
    State(state): State<AppState>,
    Require(granted): Require<GoodsReceiptView>,
    ValidQuery(query): ValidQuery<MaterialReceiptQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Word(
        state
            .material_receipt_service
            .docx(granted, query.month)
            .await?,
    ))
}

pub async fn material_receipts_xlsx_handler(
    State(state): State<AppState>,
    Require(granted): Require<GoodsReceiptView>,
    ValidQuery(query): ValidQuery<MaterialReceiptQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Excel(
        state
            .material_receipt_service
            .xlsx(granted, query.month)
            .await?,
    ))
}

pub async fn get_report_signers_handler(
    State(state): State<AppState>,
    Require(granted): Require<GoodsReceiptView>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.material_receipt_service.signers(granted).await?))
}

pub async fn save_report_signers_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<GoodsReceiptPost>,
    ValidatedBodyJson(body): ValidatedBodyJson<SaveSignersRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .material_receipt_service
            .save_signers(granted, &actor, body)
            .await?,
    ))
}
