use chrono::NaiveDate;
use uuid::Uuid;

use crate::{
    entities::item_file::{DocType, ItemDocumentRecord, ItemImageRecord},
    repositories::RepoError,
};

pub const MAX_IMAGES_PER_ITEM: i64 = 10;
pub const IMAGE_DELETE_DELAY_SECS: u32 = 3600;
pub const DOCUMENT_DELETE_DELAY_SECS: u32 = 600;

pub const FK_ITEM_DOCUMENTS_VENDOR: &str = "fk_item_documents_vendor_id";
pub const CHK_ITEM_DOCUMENTS_EXPIRES_ON: &str = "chk_item_documents_expires_on";

#[derive(Debug, Clone)]
pub struct NewItemImage {
    pub file_id: Uuid,
    pub destination: String,
    pub original_name: String,
    pub mime_type: &'static str,
    pub size: i64,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageWrite {
    Done(ItemImageRecord),
    ItemNotFound,
    TooMany,
}

#[derive(Debug, Clone)]
pub struct NewItemDocument {
    pub file_id: Uuid,
    pub destination: String,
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
    pub current_only: bool,
}

pub trait ItemFileRepo: Send + Sync {
    fn images(
        &self,
        item_id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<ItemImageRecord>>, RepoError>> + Send;

    fn add_image(
        &self,
        item_id: Uuid,
        image: NewItemImage,
        uploader: Uuid,
    ) -> impl Future<Output = Result<ImageWrite, RepoError>> + Send;

    fn set_primary_image(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<Option<ItemImageRecord>, RepoError>> + Send;

    fn delete_image(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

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

    fn add_document(
        &self,
        item_id: Uuid,
        document: NewItemDocument,
        uploader: Uuid,
    ) -> impl Future<Output = Result<DocumentWrite, RepoError>> + Send;

    fn update_document(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        patch: ItemDocumentPatch,
        actor: &str,
    ) -> impl Future<Output = Result<DocumentWrite, RepoError>> + Send;

    fn delete_document(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}
