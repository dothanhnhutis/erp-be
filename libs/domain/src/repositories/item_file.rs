//! Ảnh + tài liệu của hàng hoá. Object do application upload trước; repo ghi DB và xếp job
//! outbox xoá object trong cùng transaction (không bao giờ mất dấu file cần xoá).
//!
//! Mọi thao tác ghi khoá dòng `items` (`FOR UPDATE`) trước: đếm ảnh, đổi ảnh chính và xoá hàng
//! hoá chạy tuần tự.

use chrono::NaiveDate;
use uuid::Uuid;

use crate::{
    entities::item_file::{DocType, ItemDocumentRecord, ItemImageRecord},
    repositories::RepoError,
};

/// Số ảnh tối đa của một hàng hoá.
pub const MAX_IMAGES_PER_ITEM: i64 = 10;
/// Hẹn giờ xoá object ảnh (giây): client đang giữ URL cũ (cache) vẫn hiện được một lúc.
pub const IMAGE_DELETE_DELAY_SECS: u32 = 3600;
/// Hẹn giờ xoá object tài liệu (giây), lâu hơn hạn của URL tải đã cấp.
pub const DOCUMENT_DELETE_DELAY_SECS: u32 = 600;

pub const FK_ITEM_DOCUMENTS_VENDOR: &str = "fk_item_documents_vendor_id";
pub const CHK_ITEM_DOCUMENTS_EXPIRES_ON: &str = "chk_item_documents_expires_on";

/// Ảnh vừa upload xong lên storage, chờ ghi DB.
#[derive(Debug, Clone)]
pub struct NewItemImage {
    pub file_id: Uuid,
    /// `items/{item_id}/images/{file_id}`.
    pub destination: String,
    pub original_name: String,
    pub mime_type: &'static str,
    /// Byte của ảnh chính.
    pub size: i64,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageWrite {
    Done(ItemImageRecord),
    ItemNotFound,
    /// Đã đủ [`MAX_IMAGES_PER_ITEM`] ảnh.
    TooMany,
}

/// Tài liệu vừa upload xong lên storage, chờ ghi DB. Text đã trim, rỗng → `None`.
#[derive(Debug, Clone)]
pub struct NewItemDocument {
    pub file_id: Uuid,
    /// `items/{item_id}/documents`.
    pub destination: String,
    /// `{file_id}.{ext}`.
    pub file_name: String,
    pub original_name: String,
    pub mime_type: &'static str,
    pub size: i64,
    pub doc_type: DocType,
    pub vendor_id: Option<Uuid>,
    pub title: String,
    pub version: Option<String>,
    pub issued_on: Option<NaiveDate>,
    pub expires_on: Option<NaiveDate>,
    pub notes: Option<String>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị.
#[derive(Debug, Clone, Default)]
pub struct ItemDocumentPatch {
    pub doc_type: Option<DocType>,
    pub vendor_id: Option<Option<Uuid>>,
    pub title: Option<String>,
    pub version: Option<Option<String>>,
    pub issued_on: Option<Option<NaiveDate>>,
    pub expires_on: Option<Option<NaiveDate>>,
    pub notes: Option<Option<String>>,
}

impl ItemDocumentPatch {
    pub fn is_empty(&self) -> bool {
        self.doc_type.is_none()
            && self.vendor_id.is_none()
            && self.title.is_none()
            && self.version.is_none()
            && self.issued_on.is_none()
            && self.expires_on.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentWrite {
    Done(Box<ItemDocumentRecord>),
    ItemNotFound,
    DocumentNotFound,
    VendorNotFound,
    VendorInactive,
}

#[derive(Debug, Clone, Default)]
pub struct ItemDocumentFilter {
    pub doc_type: Option<DocType>,
    pub vendor_id: Option<Uuid>,
    /// Chỉ bản hiện hành.
    pub current_only: bool,
}

pub trait ItemFileRepo: Send + Sync {
    /// Ảnh chính trước, rồi theo thời điểm upload. `None` nếu hàng hoá không tồn tại.
    fn images(
        &self,
        item_id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<ItemImageRecord>>, RepoError>> + Send;

    /// Ảnh đầu tiên tự thành ảnh chính. `uploader` = `files.uploaded_by` (và người ghi audit).
    fn add_image(
        &self,
        item_id: Uuid,
        image: NewItemImage,
        uploader: Uuid,
    ) -> impl Future<Output = Result<ImageWrite, RepoError>> + Send;

    /// `None` nếu hàng hoá không có ảnh này.
    fn set_primary_image(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<Option<ItemImageRecord>, RepoError>> + Send;

    /// Xoá ảnh, xoá mềm `files`, hẹn xoá object sau [`IMAGE_DELETE_DELAY_SECS`]. Xoá ảnh chính
    /// → ảnh cũ nhất còn lại lên thay. `false` nếu hàng hoá không có ảnh này.
    fn delete_image(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    /// Theo loại, rồi mới nhất trước. `None` nếu hàng hoá không tồn tại.
    fn documents(
        &self,
        item_id: Uuid,
        filter: &ItemDocumentFilter,
    ) -> impl Future<Output = Result<Option<Vec<ItemDocumentRecord>>, RepoError>> + Send;

    fn find_document(
        &self,
        item_id: Uuid,
        file_id: Uuid,
    ) -> impl Future<Output = Result<Option<ItemDocumentRecord>, RepoError>> + Send;

    /// NCC (nếu có) phải tồn tại và đang bật, khoá `FOR SHARE`. Không bắt buộc NCC có trong
    /// danh sách hàng của họ: tài liệu thường được thu trước khi duyệt NCC.
    fn add_document(
        &self,
        item_id: Uuid,
        document: NewItemDocument,
        uploader: Uuid,
    ) -> impl Future<Output = Result<DocumentWrite, RepoError>> + Send;

    /// Đổi sang NCC khác: NCC mới phải đang bật. Ngày sai thứ tự →
    /// `CheckViolation(CHK_ITEM_DOCUMENTS_EXPIRES_ON)`.
    fn update_document(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        patch: ItemDocumentPatch,
        actor: &str,
    ) -> impl Future<Output = Result<DocumentWrite, RepoError>> + Send;

    /// Xoá tài liệu, xoá mềm `files`, hẹn xoá object sau [`DOCUMENT_DELETE_DELAY_SECS`].
    /// `false` nếu hàng hoá không có tài liệu này.
    fn delete_document(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}
