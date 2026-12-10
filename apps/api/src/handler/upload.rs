//! Đọc body `multipart/form-data` của các route upload: một field file `file` + các field text.
//!
//! - File: cộng dồn từng chunk, vượt `max_bytes` → 422 ngay (không đọc tiếp). Route còn có
//!   `DefaultBodyLimit` chặn body quá lớn ở tầng dưới (413).
//! - Field text: tối đa [`MAX_TEXT_FIELD_BYTES`] byte, UTF-8, mỗi tên một lần. Field rỗng bị bỏ
//!   qua (form gửi ô trống) → coi như không gửi. Gom thành JSON object để deserialize vào DTO
//!   (`deny_unknown_fields` chặn field lạ).

use application::errors::AppError;
use axum::extract::{Multipart, multipart::Field};
use serde_json::{Map, Value};

use crate::errors::ApiError;

pub const FILE_FIELD: &str = "file";
pub const MAX_TEXT_FIELD_BYTES: usize = 2 * 1024;
/// Phần đầu multipart (boundary, header của field, field text) ngoài nội dung file.
pub const MULTIPART_OVERHEAD: usize = 64 * 1024;
const MISSING_FILE: &str = "Thiếu file (field `file`)";

#[derive(Debug)]
pub struct Upload {
    /// Tên file client gửi (chỉ để tra cứu, service làm sạch).
    pub file_name: Option<String>,
    pub bytes: Vec<u8>,
    pub fields: Map<String, Value>,
}

impl Upload {
    /// Deserialize các field text vào DTO; sai kiểu / field lạ → 422.
    pub fn fields<T: serde::de::DeserializeOwned>(&self) -> Result<T, ApiError> {
        serde_json::from_value(Value::Object(self.fields.clone()))
            .map_err(|e| AppError::Validation(format!("Dữ liệu không hợp lệ: {e}")).into())
    }
}

/// `too_large`: thông báo khi file vượt `max_bytes`.
pub async fn read_upload(
    multipart: &mut Multipart,
    max_bytes: usize,
    too_large: &str,
) -> Result<Upload, ApiError> {
    read_upload_with_text_limit(multipart, max_bytes, too_large, MAX_TEXT_FIELD_BYTES).await
}

/// Như [`read_upload`] nhưng field text tối đa `max_text_bytes` byte (vd ghi chú 1000 ký tự
/// tiếng Việt vượt 2 KB).
pub async fn read_upload_with_text_limit(
    multipart: &mut Multipart,
    max_bytes: usize,
    too_large: &str,
    max_text_bytes: usize,
) -> Result<Upload, ApiError> {
    let mut file: Option<(Option<String>, Vec<u8>)> = None;
    let mut fields = Map::new();
    while let Some(mut field) = multipart.next_field().await? {
        let Some(name) = field.name().map(str::to_owned) else {
            continue;
        };
        if name == FILE_FIELD {
            if file.is_some() {
                return Err(AppError::Validation("Chỉ gửi một file mỗi lần".into()).into());
            }
            let file_name = field.file_name().map(str::to_owned);
            let bytes = read_limited(&mut field, max_bytes, too_large).await?;
            file = Some((file_name, bytes));
            continue;
        }
        let message = format!("Trường `{name}` tối đa {max_text_bytes} byte");
        let bytes = read_limited(&mut field, max_text_bytes, &message).await?;
        let text = String::from_utf8(bytes)
            .map_err(|_| AppError::Validation(format!("Trường `{name}` không phải UTF-8")))?;
        if fields.contains_key(&name) {
            return Err(AppError::Validation(format!("Trường `{name}` bị gửi nhiều lần")).into());
        }
        if !text.trim().is_empty() {
            fields.insert(name, Value::String(text));
        }
    }
    let Some((file_name, bytes)) = file.filter(|(_, b)| !b.is_empty()) else {
        return Err(AppError::Validation(MISSING_FILE.into()).into());
    };
    Ok(Upload {
        file_name,
        bytes,
        fields,
    })
}

async fn read_limited(
    field: &mut Field<'_>,
    max_bytes: usize,
    too_large: &str,
) -> Result<Vec<u8>, ApiError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = field.chunk().await? {
        if bytes.len() + chunk.len() > max_bytes {
            return Err(AppError::Validation(too_large.to_owned()).into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
