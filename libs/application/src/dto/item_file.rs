//! Ảnh (`/items/{id}/images`) và tài liệu (`/items/{id}/documents`) của hàng hoá.
//!
//! - Upload là `multipart/form-data`: field `file` + các field text (tài liệu). API gom field
//!   text thành JSON object (bỏ field rỗng) rồi deserialize vào [`CreateItemDocumentRequest`].
//! - Ảnh: URL công khai (bucket public). Tài liệu: không có URL cố định, tải qua
//!   `GET .../download` (URL ký sống vài phút).

use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::item_file::{DocType, ItemDocumentRecord, ItemImageRecord, ItemImageRef},
    repositories::item_file::ItemDocumentFilter,
    storage::PresignedUrl,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::{
    dto::{
        auth::serialize_dt_to_3millis,
        purchasing::{UserRefResponse, VendorRefResponse, nullable},
    },
    media::PublicUrls,
};

pub const DOCUMENT_TITLE_MAX_CHARS: usize = 255;

/// Ảnh chính trong danh sách / chi tiết hàng hoá.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ItemImageUrls {
    /// Cạnh dài tối đa 1600 px.
    pub url: String,
    /// Cạnh dài tối đa 400 px.
    pub thumbnail_url: String,
}

impl ItemImageUrls {
    pub fn new(image: &ItemImageRef, urls: &PublicUrls) -> Self {
        Self {
            url: urls.url(&image.main_key()),
            thumbnail_url: urls.url(&image.thumb_key()),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ItemImageResponse {
    /// Id file (dùng trong `/images/{image_id}`).
    pub id: Uuid,
    #[serde(flatten)]
    pub urls: ItemImageUrls,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    pub size: i64,
    pub original_name: String,
    pub uploaded_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl ItemImageResponse {
    pub fn new(r: ItemImageRecord, urls: &PublicUrls) -> Self {
        Self {
            id: r.image.file_id,
            urls: ItemImageUrls::new(&r.image, urls),
            width: r.width,
            height: r.height,
            is_primary: r.is_primary,
            size: r.size,
            original_name: r.original_name,
            uploaded_by: r.uploaded_by.into(),
            created_at: r.created_at,
        }
    }
}

/// Các field text của `POST /items/{id}/documents` (multipart).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateItemDocumentRequest {
    pub doc_type: DocType,
    /// Mặc định = tên file (bỏ đuôi).
    #[validate(length(max = 255, message = "Tiêu đề tối đa 255 ký tự"))]
    pub title: Option<String>,
    /// NCC / nhà sản xuất cấp tài liệu; bỏ trống = tài liệu nội bộ.
    pub vendor_id: Option<Uuid>,
    #[validate(length(max = 50, message = "Phiên bản tối đa 50 ký tự"))]
    pub version: Option<String>,
    pub issued_on: Option<NaiveDate>,
    pub expires_on: Option<NaiveDate>,
    #[validate(length(max = 1000, message = "Ghi chú tối đa 1000 ký tự"))]
    pub notes: Option<String>,
}

/// `PATCH /items/{id}/documents/{document_id}`. Text: `""` = xoá. `vendor_id`, ngày: `null` = xoá.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateItemDocumentRequest {
    pub doc_type: Option<DocType>,
    #[validate(length(max = 255, message = "Tiêu đề tối đa 255 ký tự"))]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub vendor_id: Option<Option<Uuid>>,
    #[validate(length(max = 50, message = "Phiên bản tối đa 50 ký tự"))]
    pub version: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub issued_on: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "nullable")]
    pub expires_on: Option<Option<NaiveDate>>,
    #[validate(length(max = 1000, message = "Ghi chú tối đa 1000 ký tự"))]
    pub notes: Option<String>,
}

/// `GET /items/{id}/documents?doc_type=&vendor_id=&current_only=`
#[derive(Debug, Default, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ItemDocumentListQuery {
    pub doc_type: Option<DocType>,
    pub vendor_id: Option<Uuid>,
    /// `true` = chỉ bản hiện hành.
    pub current_only: Option<bool>,
}

impl ItemDocumentListQuery {
    pub fn to_filter(&self) -> ItemDocumentFilter {
        ItemDocumentFilter {
            doc_type: self.doc_type,
            vendor_id: self.vendor_id,
            current_only: self.current_only.unwrap_or(false),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ItemDocumentResponse {
    pub id: Uuid,
    pub doc_type: DocType,
    pub vendor: Option<VendorRefResponse>,
    pub title: String,
    pub version: Option<String>,
    pub issued_on: Option<NaiveDate>,
    pub expires_on: Option<NaiveDate>,
    pub notes: Option<String>,
    /// Tên file khi tải về.
    pub original_name: String,
    pub mime_type: String,
    pub size: i64,
    pub uploaded_by: UserRefResponse,
    /// MSDS / TDS / COMPOSITION / SPECIFICATION: bản mới nhất của nhóm (loại, NCC).
    /// CERTIFICATE / OTHER: luôn `true`.
    pub is_current: bool,
    /// `expires_on` đã qua (giờ Việt Nam).
    pub is_expired: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<ItemDocumentRecord> for ItemDocumentResponse {
    fn from(r: ItemDocumentRecord) -> Self {
        Self {
            id: r.file_id,
            doc_type: r.doc_type,
            vendor: r.vendor.map(Into::into),
            title: r.title,
            version: r.version,
            issued_on: r.issued_on,
            expires_on: r.expires_on,
            notes: r.notes,
            original_name: r.original_name,
            mime_type: r.mime_type,
            size: r.size,
            uploaded_by: r.uploaded_by.into(),
            is_current: r.is_current,
            is_expired: r.is_expired,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// `GET /items/{id}/documents/{document_id}/download`: mở `url` trong tab mới (PDF xem ngay,
/// Word tải về) trước `expires_at`.
#[derive(Debug, Serialize)]
pub struct DocumentDownloadResponse {
    pub url: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub expires_at: DateTime<Utc>,
}

impl From<PresignedUrl> for DocumentDownloadResponse {
    fn from(p: PresignedUrl) -> Self {
        Self {
            url: p.url,
            expires_at: p.expires_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn create_request_parses_form_fields_and_rejects_unknown() {
        let req: CreateItemDocumentRequest = serde_json::from_value(json!({
            "doc_type": "MSDS", "issued_on": "2026-01-15", "vendor_id": Uuid::nil(),
        }))
        .unwrap();
        assert_eq!(req.doc_type, DocType::Msds);
        assert_eq!(req.issued_on, NaiveDate::from_ymd_opt(2026, 1, 15));
        for bad in [
            json!({"doc_type": "COA"}),
            json!({"doc_type": "MSDS", "issued_on": "15/01/2026"}),
            json!({"doc_type": "MSDS", "uploaded_by": "x"}),
            json!({}),
        ] {
            assert!(
                serde_json::from_value::<CreateItemDocumentRequest>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        let long: CreateItemDocumentRequest =
            serde_json::from_value(json!({"doc_type": "TDS", "title": "x".repeat(256)})).unwrap();
        assert!(long.validate().is_err());
    }

    #[test]
    fn patch_distinguishes_absent_from_null() {
        let req: UpdateItemDocumentRequest =
            serde_json::from_value(json!({"vendor_id": null, "title": "MSDS v2"})).unwrap();
        assert_eq!(req.vendor_id, Some(None));
        assert_eq!(req.issued_on, None);
        assert!(
            serde_json::from_value::<UpdateItemDocumentRequest>(json!({"file_id": "x"})).is_err()
        );
    }
}
