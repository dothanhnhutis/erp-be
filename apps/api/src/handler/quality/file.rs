use application::{
    dto::quality::QualityFileRequest, media::coa::MAX_COA_BYTES,
    services::quality::file::FILE_TOO_LARGE,
};
use axum::{
    Json,
    extract::{Multipart, State},
    http::StatusCode,
    response::IntoResponse,
};
use domain::{entities::quality::QualityDoc, permissions::StockView};
use uuid::Uuid;
use validator::Validate;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
    },
    handler::upload::read_upload,
    state::AppState,
};

pub async fn list_quality_files_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath((doc, id)): ValidPath<(QualityDoc, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.quality_file_service.list(granted, doc, id).await?,
    ))
}

pub async fn attach_quality_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidPath((doc, id)): ValidPath<(QualityDoc, Uuid)>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let upload = read_upload(&mut multipart, MAX_COA_BYTES, FILE_TOO_LARGE).await?;
    let req: QualityFileRequest = upload.fields()?;
    req.validate()?;
    let files = state
        .quality_file_service
        .attach(&actor, doc, id, upload.file_name, upload.bytes, req)
        .await?;
    Ok((StatusCode::CREATED, Json(files)))
}

pub async fn download_quality_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockView>,
    ValidPath((doc, id, file_id)): ValidPath<(QualityDoc, Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .quality_file_service
            .download(granted, &actor, doc, id, file_id)
            .await?,
    ))
}
