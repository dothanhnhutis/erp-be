//! Ảnh (bucket public) và tài liệu (bucket private) của hàng hoá.
//!
//! - Ảnh: `items/{item_id}/images/{file_id}/main.jpg` + `thumb.jpg`, tối đa 1 ảnh chính.
//! - Tài liệu: `items/{item_id}/documents/{file_id}.{pdf|doc|docx}`. Giữ lịch sử, bản hiện hành
//!   tính khi đọc (xem [`DocType::is_versioned`]).

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{purchase_order::UserRef, vendor::VendorRef},
    errors::DomainError,
};

/// Tên object trong thư mục của một ảnh hàng hoá: `{destination}/{tên}`.
pub const ITEM_IMAGE_MAIN_FILE: &str = "main.jpg";
pub const ITEM_IMAGE_THUMB_FILE: &str = "thumb.jpg";

/// Loại tài liệu (khớp CHECK `chk_item_documents_doc_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DocType {
    /// Phiếu an toàn hoá chất (MSDS / SDS).
    Msds,
    /// Tài liệu kỹ thuật (Technical Data Sheet).
    Tds,
    /// Bảng thành phần.
    Composition,
    /// Tiêu chuẩn kỹ thuật / spec.
    Specification,
    /// Chứng nhận (Halal, ISO, hữu cơ...): nhiều bản cùng hiệu lực.
    Certificate,
    Other,
}

impl DocType {
    pub const ALL: [DocType; 6] = [
        DocType::Msds,
        DocType::Tds,
        DocType::Composition,
        DocType::Specification,
        DocType::Certificate,
        DocType::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DocType::Msds => "MSDS",
            DocType::Tds => "TDS",
            DocType::Composition => "COMPOSITION",
            DocType::Specification => "SPECIFICATION",
            DocType::Certificate => "CERTIFICATE",
            DocType::Other => "OTHER",
        }
    }

    /// `true` = mỗi (loại, NCC) chỉ một bản hiện hành: bản mới thay bản cũ. `false` = các bản
    /// độc lập, cùng hiện hành (chứng nhận Halal và ISO cùng có hiệu lực).
    pub fn is_versioned(self) -> bool {
        !matches!(self, DocType::Certificate | DocType::Other)
    }
}

impl std::str::FromStr for DocType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        DocType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidDocType(s.to_owned()))
    }
}

/// Vị trí object của một ảnh. `destination` = `items/{item_id}/images/{file_id}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemImageRef {
    pub file_id: Uuid,
    pub destination: String,
}

impl ItemImageRef {
    pub fn main_key(&self) -> String {
        format!("{}/{ITEM_IMAGE_MAIN_FILE}", self.destination)
    }

    pub fn thumb_key(&self) -> String {
        format!("{}/{ITEM_IMAGE_THUMB_FILE}", self.destination)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemImageRecord {
    pub image: ItemImageRef,
    pub item_id: Uuid,
    /// Kích thước ảnh chính (px).
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    /// Byte của ảnh chính.
    pub size: i64,
    pub original_name: String,
    pub uploaded_by: UserRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDocumentRecord {
    pub file_id: Uuid,
    pub item_id: Uuid,
    pub doc_type: DocType,
    /// NCC / nhà sản xuất cấp tài liệu; `None` = tài liệu nội bộ.
    pub vendor: Option<VendorRef>,
    pub title: String,
    pub version: Option<String>,
    pub issued_on: Option<NaiveDate>,
    pub expires_on: Option<NaiveDate>,
    pub notes: Option<String>,
    /// Key trong bucket private.
    pub key: String,
    /// Tên file khi tải về (đuôi đã khớp `mime_type`).
    pub original_name: String,
    pub mime_type: String,
    pub size: i64,
    pub uploaded_by: UserRef,
    /// Loại có phiên bản: bản xếp đầu nhóm (loại, NCC) theo `issued_on` (thiếu thì ngày upload)
    /// rồi thời điểm upload. Loại khác: luôn `true`.
    pub is_current: bool,
    /// `expires_on` trước hôm nay (giờ Việt Nam).
    pub is_expired: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn doc_type_roundtrips_and_rejects_unknown() {
        for t in DocType::ALL {
            assert_eq!(DocType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        assert!(DocType::from_str("COA").is_err());
        assert!(DocType::Msds.is_versioned() && !DocType::Certificate.is_versioned());
    }
}
