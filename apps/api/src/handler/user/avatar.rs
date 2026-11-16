//! Ảnh đại diện của tôi: upload (multipart, field `file`), xoá.

use application::{errors::AppError, services::avatar_service::MAX_UPLOAD_BYTES};
use axum::{
    Json,
    extract::{Multipart, State},
    http::StatusCode,
    response::IntoResponse,
};

use crate::{errors::ApiError, extractors::user::Me, state::AppState};

const FILE_FIELD: &str = "file";
const MISSING_FILE: &str = "Thiếu file ảnh (field `file`)";

/// `PUT /users/me/avatar` — `multipart/form-data`, field `file` (JPG/PNG/WebP, tối đa 5 MB).
/// Không tin `Content-Type` / tên file client gửi: service tự nhận dạng và mã hoá lại ảnh.
pub async fn upload_avatar_handler(
    State(state): State<AppState>,
    Me(user): Me,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let mut upload = None;
    while let Some(mut field) = multipart.next_field().await? {
        if field.name() != Some(FILE_FIELD) {
            continue;
        }
        let name = field.file_name().map(str::to_owned);
        let mut bytes = Vec::new();
        while let Some(chunk) = field.chunk().await? {
            if bytes.len() + chunk.len() > MAX_UPLOAD_BYTES {
                return Err(AppError::Validation("Ảnh tối đa 5 MB".into()).into());
            }
            bytes.extend_from_slice(&chunk);
        }
        upload = Some((name, bytes));
        break;
    }
    let Some((name, bytes)) = upload.filter(|(_, b)| !b.is_empty()) else {
        return Err(AppError::Validation(MISSING_FILE.into()).into());
    };

    let avatar = state.avatar_service.upload(user.id, name, bytes).await?;
    Ok(Json(avatar))
}

/// `DELETE /users/me/avatar` → 204.
pub async fn delete_avatar_handler(
    State(state): State<AppState>,
    Me(user): Me,
) -> Result<impl IntoResponse, ApiError> {
    state.avatar_service.remove(user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}
