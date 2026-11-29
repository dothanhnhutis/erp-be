//! Ảnh + tài liệu của hàng hoá. Thứ tự extractor: `Require<P>` trước path/body → thiếu quyền
//! nhận 403 trước 400/422; `Multipart` đọc body nên luôn đứng cuối.
//!
//! Không tin `Content-Type` / tên file client gửi: service tự nhận dạng nội dung.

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

/// `POST /items/{id}/images` — multipart, field `file` (JPG / PNG / WebP, tối đa 10 MB) → 201.
/// Ảnh được mã hoá lại thành JPEG (bỏ EXIF / GPS): bản chính cạnh dài ≤ 1600 px, bản nhỏ ≤ 400 px.
/// Ảnh đầu tiên tự thành ảnh chính; tối đa 10 ảnh → 409.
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

/// `PUT /items/{id}/images/{image_id}/primary` → ảnh vừa thành ảnh chính.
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

/// `DELETE /items/{id}/images/{image_id}` → 204. Xoá ảnh chính → ảnh cũ nhất còn lại lên thay.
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

/// `GET /items/{id}/documents?doc_type=&vendor_id=&current_only=` — theo loại (MSDS, TDS,
/// COMPOSITION, SPECIFICATION, CERTIFICATE, OTHER), bản hiện hành trước.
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

/// `POST /items/{id}/documents` — multipart: `file` (PDF / DOCX / DOC, tối đa 20 MB; Word có
/// macro bị từ chối) + `doc_type`, `title?`, `vendor_id?`, `version?`, `issued_on?`,
/// `expires_on?` (YYYY-MM-DD), `notes?` → 201. Bản mới không xoá bản cũ (giữ lịch sử).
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

/// `PATCH /items/{id}/documents/{document_id}` — `{doc_type?, title?, vendor_id?, version?,
/// issued_on?, expires_on?, notes?}`. Text `""` = xoá; `vendor_id` / ngày `null` = xoá.
/// Không thay được file: upload bản mới.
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

/// `DELETE /items/{id}/documents/{document_id}` → 204. Chỉ dùng khi upload nhầm (có audit).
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

/// `GET /items/{id}/documents/{document_id}/download` → `{url, expires_at}`: URL ký sống 5 phút.
/// PDF mở ngay trên trình duyệt, Word tải về.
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
