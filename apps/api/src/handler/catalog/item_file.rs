use application::{
    dto::item_file::{CreateItemDocumentRequest, ItemDocumentListQuery, UpdateItemDocumentRequest},
    errors::AppError,
    services::catalog::item_file::{
        DOCUMENT_TOO_LARGE, IMAGE_TOO_LARGE, MAX_DOCUMENT_BYTES, MAX_IMAGE_BYTES,
    },
};
use axum::{
    Json,
    extract::{Multipart, State},
    http::StatusCode,
    response::IntoResponse,
};
use domain::permissions::{ItemUpdate, ItemView};
use uuid::Uuid;
use validator::Validate;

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

pub async fn upload_item_image_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath(item_id): ValidPath<Uuid>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let upload = read_upload(&mut multipart, MAX_IMAGE_BYTES, IMAGE_TOO_LARGE).await?;
    if !upload.fields.is_empty() {
        return Err(AppError::Validation("Upload ảnh chỉ nhận field `file`".into()).into());
    }
    let image = state
        .item_file_service
        .upload_image(granted, &actor, item_id, upload.file_name, upload.bytes)
        .await?;
    Ok((StatusCode::CREATED, Json(image)))
}

pub async fn set_primary_item_image_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath((item_id, image_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .item_file_service
            .set_primary_image(granted, &actor, item_id, image_id)
            .await?,
    ))
}

pub async fn delete_item_image_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath((item_id, image_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .item_file_service
        .delete_image(granted, &actor, item_id, image_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_item_documents_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidPath(item_id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<ItemDocumentListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .item_file_service
            .documents(granted, item_id, query)
            .await?,
    ))
}

pub async fn upload_item_document_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath(item_id): ValidPath<Uuid>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let upload = read_upload(&mut multipart, MAX_DOCUMENT_BYTES, DOCUMENT_TOO_LARGE).await?;
    let req: CreateItemDocumentRequest = upload.fields()?;
    req.validate()?;
    let document = state
        .item_file_service
        .upload_document(
            granted,
            &actor,
            item_id,
            upload.file_name,
            upload.bytes,
            req,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(document)))
}

pub async fn update_item_document_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath((item_id, document_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateItemDocumentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .item_file_service
            .update_document(granted, &actor, item_id, document_id, body)
            .await?,
    ))
}

pub async fn delete_item_document_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath((item_id, document_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .item_file_service
        .delete_document(granted, &actor, item_id, document_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn download_item_document_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemView>,
    ValidPath((item_id, document_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .item_file_service
            .download_document(granted, &actor, item_id, document_id)
            .await?,
    ))
}
