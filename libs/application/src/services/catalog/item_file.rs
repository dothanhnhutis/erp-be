//! Ảnh (bucket public) và tài liệu (bucket private) của hàng hoá.
//!
//! Upload: kiểm tra nội dung (ảnh: xử lý lại trong `spawn_blocking`, giới hạn số ảnh xử lý cùng
//! lúc; tài liệu: nhận dạng PDF / Word, chặn macro) → đưa object lên storage → ghi DB. Ghi DB
//! thất bại hoặc bị từ chối → xoá ngay object vừa upload để không để lại file mồ côi.
//! Xoá: repo xoá dòng + xếp job xoá object trong cùng transaction.

use std::time::Duration;

use domain::{
    entities::item_file::ItemImageRef,
    permissions::{ItemUpdate, ItemView},
    repositories::item_file::{
        DocumentWrite, ImageWrite, ItemDocumentPatch, ItemFileRepo, MAX_IMAGES_PER_ITEM,
        NewItemDocument, NewItemImage,
    },
    storage::ObjectStorage,
};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
    authz::{Actor, Granted},
    dto::item_file::{
        CreateItemDocumentRequest, DOCUMENT_TITLE_MAX_CHARS, DocumentDownloadResponse,
        ItemDocumentListQuery, ItemDocumentResponse, ItemImageResponse, UpdateItemDocumentRequest,
    },
    errors::AppError,
    media::{
        PublicUrls, clean_file_name, content_disposition,
        document::{self, DocumentKind},
        document_file_name, document_stem,
        item_image::{self, CONTENT_TYPE as IMAGE_CONTENT_TYPE, ItemImageError},
    },
    services::{
        avatar_service::CACHE_CONTROL,
        catalog::item::ITEM_NOT_FOUND,
        master_data::{normalize_name, normalize_optional_text},
        purchasing::purchase_order::VENDOR_INACTIVE,
        purchasing::vendor::VENDOR_NOT_FOUND,
        user_service::NOTHING_TO_UPDATE,
    },
};

pub use crate::media::document::MAX_DOCUMENT_BYTES;

/// Kích thước file ảnh tối đa (API chặn body lớn hơn trước khi tới đây).
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const IMAGE_TOO_LARGE: &str = "Ảnh tối đa 10 MB";
pub const DOCUMENT_TOO_LARGE: &str = "Tài liệu tối đa 20 MB";
pub const IMAGE_NOT_FOUND: &str = "Không tìm thấy ảnh của hàng hoá";
pub const DOCUMENT_NOT_FOUND: &str = "Không tìm thấy tài liệu của hàng hoá";
pub const DOCUMENT_TITLE_REQUIRED: &str = "Tiêu đề tài liệu không được để trống (tối đa 255 ký tự)";
pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới upload được ảnh và tài liệu";
const STORAGE_FAILED: &str = "Không lưu được file, vui lòng thử lại sau";
/// Hạn của URL tải tài liệu: đủ để mở, ngắn để link lỡ chia sẻ cũng sớm vô dụng.
pub const DOWNLOAD_TTL: Duration = Duration::from_secs(5 * 60);
/// Số ảnh được xử lý cùng lúc: upload dồn dập không chiếm hết CPU của API.
const MAX_CONCURRENT_PROCESSING: usize = 2;

pub fn too_many_images() -> String {
    format!("Mỗi hàng hoá tối đa {MAX_IMAGES_PER_ITEM} ảnh; hãy xoá bớt ảnh cũ")
}

pub struct ItemFileService<R, ST>
where
    R: ItemFileRepo,
    ST: ObjectStorage,
{
    repo: R,
    storage: ST,
    urls: PublicUrls,
    processing: Semaphore,
}

fn uploader(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

impl<R, ST> ItemFileService<R, ST>
where
    R: ItemFileRepo,
    ST: ObjectStorage,
{
    pub fn new(repo: R, storage: ST, urls: PublicUrls) -> Self {
        Self {
            repo,
            storage,
            urls,
            processing: Semaphore::new(MAX_CONCURRENT_PROCESSING),
        }
    }

    // ------------------------------------------------------------ ảnh

    /// `POST /items/{id}/images`. Ảnh đầu tiên tự thành ảnh chính.
    pub async fn upload_image(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        item_id: Uuid,
        original_name: Option<String>,
        bytes: Vec<u8>,
    ) -> Result<ItemImageResponse, AppError> {
        let user_id = uploader(actor)?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(AppError::Validation(IMAGE_TOO_LARGE.into()));
        }
        let processed = {
            let _permit = self
                .processing
                .acquire()
                .await
                .map_err(|e| AppError::Internal(format!("semaphore xử lý ảnh: {e}")))?;
            tokio::task::spawn_blocking(move || item_image::process(&bytes))
                .await
                .map_err(|e| AppError::Internal(format!("tác vụ xử lý ảnh lỗi: {e}")))?
        }
        .map_err(image_error)?;

        let file_id = Uuid::now_v7();
        let image = ItemImageRef {
            file_id,
            destination: format!("items/{item_id}/images/{file_id}"),
        };
        let keys = [image.main_key(), image.thumb_key()];
        let new = NewItemImage {
            file_id,
            destination: image.destination.clone(),
            original_name: clean_file_name(original_name, "image"),
            mime_type: IMAGE_CONTENT_TYPE,
            size: processed.main.len() as i64,
            width: processed.width as i32,
            height: processed.height as i32,
        };
        let uploaded = tokio::try_join!(
            self.storage
                .put_public(&keys[0], processed.main, IMAGE_CONTENT_TYPE, CACHE_CONTROL),
            self.storage
                .put_public(&keys[1], processed.thumb, IMAGE_CONTENT_TYPE, CACHE_CONTROL),
        );
        if let Err(e) = uploaded {
            tracing::error!(%item_id, "upload ảnh hàng hoá lên storage lỗi: {e}");
            self.discard_public(&keys).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }

        let outcome = self.repo.add_image(item_id, new, user_id).await;
        let failure = match outcome {
            Ok(ImageWrite::Done(record)) => {
                tracing::info!(%user_id, %item_id, %file_id, "đã thêm ảnh hàng hoá");
                return Ok(ItemImageResponse::new(record, &self.urls));
            }
            Ok(ImageWrite::ItemNotFound) => AppError::NotFound(ITEM_NOT_FOUND.into()),
            Ok(ImageWrite::TooMany) => AppError::Conflict(too_many_images()),
            Err(e) => e.into(),
        };
        self.discard_public(&keys).await;
        Err(failure)
    }

    /// `PUT /items/{id}/images/{image_id}/primary`
    pub async fn set_primary_image(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        item_id: Uuid,
        image_id: Uuid,
    ) -> Result<ItemImageResponse, AppError> {
        let record = self
            .repo
            .set_primary_image(item_id, image_id, &actor.audit_id())
            .await?
            .ok_or_else(|| AppError::NotFound(IMAGE_NOT_FOUND.into()))?;
        tracing::info!(actor = %actor.audit_id(), %item_id, %image_id, "đã đổi ảnh chính");
        Ok(ItemImageResponse::new(record, &self.urls))
    }

    /// `DELETE /items/{id}/images/{image_id}`. Object bị xoá sau (job), ảnh khác lên làm ảnh chính.
    pub async fn delete_image(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        item_id: Uuid,
        image_id: Uuid,
    ) -> Result<(), AppError> {
        if !self
            .repo
            .delete_image(item_id, image_id, &actor.audit_id())
            .await?
        {
            return Err(AppError::NotFound(IMAGE_NOT_FOUND.into()));
        }
        tracing::info!(actor = %actor.audit_id(), %item_id, %image_id, "đã xoá ảnh hàng hoá");
        Ok(())
    }

    // ------------------------------------------------------------ tài liệu

    /// `GET /items/{id}/documents`
    pub async fn documents(
        &self,
        _granted: Granted<ItemView>,
        item_id: Uuid,
        query: ItemDocumentListQuery,
    ) -> Result<Vec<ItemDocumentResponse>, AppError> {
        Ok(self
            .repo
            .documents(item_id, &query.to_filter())
            .await?
            .ok_or_else(|| AppError::NotFound(ITEM_NOT_FOUND.into()))?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// `POST /items/{id}/documents`. `req` đã qua `validate()` (độ dài).
    pub async fn upload_document(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        item_id: Uuid,
        original_name: Option<String>,
        bytes: Vec<u8>,
        req: CreateItemDocumentRequest,
    ) -> Result<ItemDocumentResponse, AppError> {
        let user_id = uploader(actor)?;
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err(AppError::Validation(DOCUMENT_TOO_LARGE.into()));
        }
        // Quét cả file (tới 20 MB) → không chặn luồng async.
        let (kind, bytes) =
            tokio::task::spawn_blocking(move || document::detect(&bytes).map(|kind| (kind, bytes)))
                .await
                .map_err(|e| AppError::Internal(format!("tác vụ kiểm tra tài liệu lỗi: {e}")))?
                .map_err(|e| AppError::Validation(e.to_string()))?;

        let original_name = document_file_name(
            &clean_file_name(original_name, "tai-lieu"),
            kind.extension(),
        );
        let title = match req.title.as_deref().and_then(normalize_optional_text) {
            Some(title) => title,
            None => document_stem(&original_name)
                .chars()
                .take(DOCUMENT_TITLE_MAX_CHARS)
                .collect(),
        };
        let file_id = Uuid::now_v7();
        let destination = format!("items/{item_id}/documents");
        let file_name = format!("{file_id}.{}", kind.extension());
        let key = format!("{destination}/{file_name}");
        let new = NewItemDocument {
            file_id,
            destination,
            file_name,
            original_name,
            mime_type: kind.mime_type(),
            size: bytes.len() as i64,
            doc_type: req.doc_type,
            vendor_id: req.vendor_id,
            title,
            version: req.version.as_deref().and_then(normalize_optional_text),
            issued_on: req.issued_on,
            expires_on: req.expires_on,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
        };

        if let Err(e) = self
            .storage
            .put_private(&key, bytes, kind.mime_type())
            .await
        {
            tracing::error!(%item_id, "upload tài liệu hàng hoá lên storage lỗi: {e}");
            self.discard_private(&key).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }
        let outcome = self.repo.add_document(item_id, new, user_id).await;
        let failure = match document_write(outcome) {
            Ok(record) => {
                tracing::info!(%user_id, %item_id, %file_id, "đã thêm tài liệu hàng hoá");
                return Ok(record);
            }
            Err(e) => e,
        };
        self.discard_private(&key).await;
        Err(failure)
    }

    /// `PATCH /items/{id}/documents/{document_id}`. `req` đã qua `validate()` (độ dài).
    pub async fn update_document(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        item_id: Uuid,
        document_id: Uuid,
        req: UpdateItemDocumentRequest,
    ) -> Result<ItemDocumentResponse, AppError> {
        let patch = ItemDocumentPatch {
            doc_type: req.doc_type,
            vendor_id: req.vendor_id,
            title: req
                .title
                .as_deref()
                .map(|t| normalize_name(t, DOCUMENT_TITLE_MAX_CHARS, DOCUMENT_TITLE_REQUIRED))
                .transpose()?,
            // "" → xoá.
            version: req.version.as_deref().map(normalize_optional_text),
            issued_on: req.issued_on,
            expires_on: req.expires_on,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let outcome = self
            .repo
            .update_document(item_id, document_id, patch, &actor.audit_id())
            .await;
        let record = document_write(outcome)?;
        tracing::info!(actor = %actor.audit_id(), %item_id, %document_id, "đã sửa tài liệu hàng hoá");
        Ok(record)
    }

    /// `DELETE /items/{id}/documents/{document_id}`: chỉ khi upload nhầm (có audit).
    pub async fn delete_document(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        item_id: Uuid,
        document_id: Uuid,
    ) -> Result<(), AppError> {
        if !self
            .repo
            .delete_document(item_id, document_id, &actor.audit_id())
            .await?
        {
            return Err(AppError::NotFound(DOCUMENT_NOT_FOUND.into()));
        }
        tracing::info!(actor = %actor.audit_id(), %item_id, %document_id, "đã xoá tài liệu hàng hoá");
        Ok(())
    }

    /// `GET /items/{id}/documents/{document_id}/download`: URL ký sống [`DOWNLOAD_TTL`].
    /// PDF mở ngay trên trình duyệt, Word tải về; tên file = tên gốc (đuôi đúng nội dung).
    pub async fn download_document(
        &self,
        _granted: Granted<ItemView>,
        actor: &Actor,
        item_id: Uuid,
        document_id: Uuid,
    ) -> Result<DocumentDownloadResponse, AppError> {
        let record = self
            .repo
            .find_document(item_id, document_id)
            .await?
            .ok_or_else(|| AppError::NotFound(DOCUMENT_NOT_FOUND.into()))?;
        let inline =
            DocumentKind::from_mime_type(&record.mime_type).is_some_and(DocumentKind::opens_inline);
        let url = self
            .storage
            .presign_private_get(
                &record.key,
                DOWNLOAD_TTL,
                &record.mime_type,
                &content_disposition(inline, &record.original_name),
            )
            .await
            .map_err(|e| AppError::Internal(format!("ký URL tải tài liệu: {e}")))?;
        tracing::info!(actor = %actor.audit_id(), %item_id, %document_id, "cấp URL tải tài liệu");
        Ok(url.into())
    }

    // ------------------------------------------------------------ dọn object

    /// Xoá object vừa upload nhưng không dùng được (best-effort; lỗi chỉ ghi log).
    async fn discard_public(&self, keys: &[String]) {
        if let Err(e) = self.storage.delete_public(keys).await {
            tracing::warn!(?keys, "không xoá được ảnh hàng hoá mồ côi: {e}");
        }
    }

    async fn discard_private(&self, key: &str) {
        if let Err(e) = self.storage.delete_private(&[key.to_owned()]).await {
            tracing::warn!(%key, "không xoá được tài liệu hàng hoá mồ côi: {e}");
        }
    }
}

fn image_error(e: ItemImageError) -> AppError {
    match e {
        ItemImageError::Encode(m) => AppError::Internal(format!("mã hoá ảnh hàng hoá: {m}")),
        other => AppError::Validation(other.to_string()),
    }
}

fn document_write(
    outcome: Result<DocumentWrite, domain::repositories::RepoError>,
) -> Result<ItemDocumentResponse, AppError> {
    match outcome? {
        DocumentWrite::Done(record) => Ok((*record).into()),
        DocumentWrite::ItemNotFound => Err(AppError::NotFound(ITEM_NOT_FOUND.into())),
        DocumentWrite::DocumentNotFound => Err(AppError::NotFound(DOCUMENT_NOT_FOUND.into())),
        // NCC nằm trong dữ liệu gửi lên → lỗi dữ liệu (như đơn vị chính của hàng hoá).
        DocumentWrite::VendorNotFound => Err(AppError::Validation(VENDOR_NOT_FOUND.into())),
        DocumentWrite::VendorInactive => Err(AppError::Conflict(VENDOR_INACTIVE.into())),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::{NaiveDate, Utc};
    use domain::{
        entities::{
            item_file::{DocType, ItemDocumentRecord, ItemImageRecord},
            purchase_order::UserRef,
        },
        repositories::{RepoError, item_file::ItemDocumentFilter},
        storage::{PresignedUrl, StorageError},
    };
    use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};

    use super::*;
    use crate::{
        authz::Actor, media::document::tests::docx, services::purchasing::vendor::VENDOR_NOT_FOUND,
    };

    #[derive(Default)]
    struct FakeStorage {
        public: Mutex<Vec<(String, &'static str, &'static str)>>,
        private: Mutex<Vec<(String, &'static str, usize)>>,
        deleted_public: Mutex<Vec<String>>,
        deleted_private: Mutex<Vec<String>>,
        presigned: Mutex<Vec<(String, Duration, String, String)>>,
        /// Ghi object có key chứa chuỗi này → lỗi.
        fail_on: Option<&'static str>,
    }

    impl FakeStorage {
        fn check(&self, key: &str) -> Result<(), StorageError> {
            match self.fail_on {
                Some(f) if key.contains(f) => Err(StorageError("storage sập".into())),
                _ => Ok(()),
            }
        }
    }

    impl ObjectStorage for FakeStorage {
        async fn put_public(
            &self,
            key: &str,
            body: Vec<u8>,
            content_type: &'static str,
            cache_control: &'static str,
        ) -> Result<(), StorageError> {
            self.check(key)?;
            assert!(!body.is_empty());
            self.public
                .lock()
                .unwrap()
                .push((key.to_owned(), content_type, cache_control));
            Ok(())
        }
        async fn delete_public(&self, keys: &[String]) -> Result<(), StorageError> {
            self.deleted_public
                .lock()
                .unwrap()
                .extend(keys.iter().cloned());
            Ok(())
        }
        async fn put_private(
            &self,
            key: &str,
            body: Vec<u8>,
            content_type: &'static str,
        ) -> Result<(), StorageError> {
            self.check(key)?;
            self.private
                .lock()
                .unwrap()
                .push((key.to_owned(), content_type, body.len()));
            Ok(())
        }
        async fn delete_private(&self, keys: &[String]) -> Result<(), StorageError> {
            self.deleted_private
                .lock()
                .unwrap()
                .extend(keys.iter().cloned());
            Ok(())
        }
        async fn presign_private_get(
            &self,
            key: &str,
            ttl: Duration,
            content_type: &str,
            content_disposition: &str,
        ) -> Result<PresignedUrl, StorageError> {
            self.presigned.lock().unwrap().push((
                key.to_owned(),
                ttl,
                content_type.to_owned(),
                content_disposition.to_owned(),
            ));
            Ok(PresignedUrl {
                url: format!("https://r2.test/{key}?X-Amz-Signature=abc"),
                expires_at: Utc::now(),
            })
        }
    }

    /// `image` / `document`: kết quả ghi (Err = DB lỗi).
    #[derive(Default)]
    struct FakeRepo {
        image: Option<Result<ImageWrite, ()>>,
        document: Option<Result<DocumentWrite, ()>>,
        images: Mutex<Vec<NewItemImage>>,
        documents: Mutex<Vec<NewItemDocument>>,
        patches: Mutex<Vec<ItemDocumentPatch>>,
        found: Option<ItemDocumentRecord>,
    }

    fn db_error() -> RepoError {
        RepoError::Unexpected(Box::new(std::io::Error::other("db")))
    }

    fn user() -> UserRef {
        UserRef {
            id: Uuid::nil(),
            username: Some("kho".into()),
            email: "kho@test.vn".into(),
        }
    }

    fn image_record(new: &NewItemImage) -> ItemImageRecord {
        ItemImageRecord {
            image: ItemImageRef {
                file_id: new.file_id,
                destination: new.destination.clone(),
            },
            item_id: Uuid::nil(),
            width: new.width,
            height: new.height,
            is_primary: true,
            size: new.size,
            original_name: new.original_name.clone(),
            uploaded_by: user(),
            created_at: Utc::now(),
        }
    }

    fn document_record(mime_type: &str, original_name: &str) -> ItemDocumentRecord {
        ItemDocumentRecord {
            file_id: Uuid::now_v7(),
            item_id: Uuid::nil(),
            doc_type: DocType::Msds,
            vendor: None,
            title: "MSDS".into(),
            version: None,
            issued_on: None,
            expires_on: None,
            notes: None,
            key: "items/x/documents/y.pdf".into(),
            original_name: original_name.into(),
            mime_type: mime_type.into(),
            size: 10,
            uploaded_by: user(),
            is_current: true,
            is_expired: false,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    impl ItemFileRepo for FakeRepo {
        async fn images(&self, _: Uuid) -> Result<Option<Vec<ItemImageRecord>>, RepoError> {
            Ok(Some(vec![]))
        }
        async fn add_image(
            &self,
            _: Uuid,
            image: NewItemImage,
            _: Uuid,
        ) -> Result<ImageWrite, RepoError> {
            let record = image_record(&image);
            self.images.lock().unwrap().push(image);
            match self.image.clone() {
                None => Ok(ImageWrite::Done(record)),
                Some(Ok(w)) => Ok(w),
                Some(Err(())) => Err(db_error()),
            }
        }
        async fn set_primary_image(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<Option<ItemImageRecord>, RepoError> {
            Ok(None)
        }
        async fn delete_image(&self, _: Uuid, _: Uuid, _: &str) -> Result<bool, RepoError> {
            Ok(false)
        }
        async fn documents(
            &self,
            _: Uuid,
            _: &ItemDocumentFilter,
        ) -> Result<Option<Vec<ItemDocumentRecord>>, RepoError> {
            Ok(None)
        }
        async fn find_document(
            &self,
            _: Uuid,
            _: Uuid,
        ) -> Result<Option<ItemDocumentRecord>, RepoError> {
            Ok(self.found.clone())
        }
        async fn add_document(
            &self,
            _: Uuid,
            document: NewItemDocument,
            _: Uuid,
        ) -> Result<DocumentWrite, RepoError> {
            let record = document_record(document.mime_type, &document.original_name);
            self.documents.lock().unwrap().push(document);
            match self.document.clone() {
                None => Ok(DocumentWrite::Done(Box::new(record))),
                Some(Ok(w)) => Ok(w),
                Some(Err(())) => Err(db_error()),
            }
        }
        async fn update_document(
            &self,
            _: Uuid,
            _: Uuid,
            patch: ItemDocumentPatch,
            _: &str,
        ) -> Result<DocumentWrite, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(DocumentWrite::DocumentNotFound)
        }
        async fn delete_document(&self, _: Uuid, _: Uuid, _: &str) -> Result<bool, RepoError> {
            Ok(false)
        }
    }

    fn service(repo: FakeRepo, storage: FakeStorage) -> ItemFileService<FakeRepo, FakeStorage> {
        ItemFileService::new(repo, storage, PublicUrls::new("https://cdn.test"))
    }

    fn actor() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn update_grant() -> Granted<ItemUpdate> {
        Actor::System.require().unwrap()
    }

    fn view_grant() -> Granted<ItemView> {
        Actor::System.require().unwrap()
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(w, h, Rgba([10, 120, 200, 255]));
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&img, w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    fn msds_request() -> CreateItemDocumentRequest {
        CreateItemDocumentRequest {
            doc_type: DocType::Msds,
            title: None,
            vendor_id: None,
            version: Some("  ".into()),
            issued_on: NaiveDate::from_ymd_opt(2026, 1, 1),
            expires_on: None,
            notes: Some("  bản dịch  ".into()),
        }
    }

    #[tokio::test]
    async fn image_upload_stores_two_immutable_jpegs_then_records_them() {
        let svc = service(FakeRepo::default(), FakeStorage::default());
        let item = Uuid::now_v7();
        let res = svc
            .upload_image(
                update_grant(),
                &actor(),
                item,
                Some("C:\\anh\\bao bì.png".into()),
                png(2000, 1000),
            )
            .await
            .unwrap();

        let objects = svc.storage.public.lock().unwrap().clone();
        assert_eq!(objects.len(), 2);
        assert!(
            objects
                .iter()
                .all(|(_, ct, cc)| *ct == "image/jpeg" && *cc == CACHE_CONTROL)
        );
        let images = svc.repo.images.lock().unwrap();
        let new = &images[0];
        assert_eq!(
            new.destination,
            format!("items/{item}/images/{}", new.file_id)
        );
        assert_eq!((new.width, new.height), (1600, 800));
        assert_eq!(new.original_name, "bao bì.png");
        assert_eq!(
            res.urls.url,
            format!("https://cdn.test/{}/main.jpg", new.destination)
        );
        assert_eq!(
            res.urls.thumbnail_url,
            format!("https://cdn.test/{}/thumb.jpg", new.destination)
        );
        assert!(svc.storage.deleted_public.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn rejected_or_failed_image_writes_remove_uploaded_objects() {
        for (outcome, check) in [
            (
                Ok(ImageWrite::ItemNotFound),
                (|e: &AppError| matches!(e, AppError::NotFound(m) if m == ITEM_NOT_FOUND))
                    as fn(&AppError) -> bool,
            ),
            (
                Ok(ImageWrite::TooMany),
                |e| matches!(e, AppError::Conflict(m) if m.contains("tối đa 10 ảnh")),
            ),
            (Err(()), |e| matches!(e, AppError::Internal(_))),
        ] {
            let repo = FakeRepo {
                image: Some(outcome),
                ..Default::default()
            };
            let svc = service(repo, FakeStorage::default());
            let err = svc
                .upload_image(
                    update_grant(),
                    &actor(),
                    Uuid::now_v7(),
                    None,
                    png(300, 300),
                )
                .await
                .unwrap_err();
            assert!(check(&err), "{err:?}");
            let mut uploaded: Vec<String> = svc
                .storage
                .public
                .lock()
                .unwrap()
                .iter()
                .map(|o| o.0.clone())
                .collect();
            let mut deleted = svc.storage.deleted_public.lock().unwrap().clone();
            uploaded.sort();
            deleted.sort();
            assert_eq!(deleted, uploaded);
        }
    }

    #[tokio::test]
    async fn image_checks_happen_before_storage() {
        // Storage lỗi → không ghi DB, xoá phần đã lên.
        let svc = service(
            FakeRepo::default(),
            FakeStorage {
                fail_on: Some("thumb.jpg"),
                ..Default::default()
            },
        );
        let err = svc
            .upload_image(
                update_grant(),
                &actor(),
                Uuid::now_v7(),
                None,
                png(300, 300),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Internal(m) if m == STORAGE_FAILED),
            "{err:?}"
        );
        assert!(svc.repo.images.lock().unwrap().is_empty());
        assert_eq!(svc.storage.deleted_public.lock().unwrap().len(), 2);

        let svc = service(FakeRepo::default(), FakeStorage::default());
        for (actor, bytes, check) in [
            (
                Actor::System,
                png(300, 300),
                (|e: &AppError| matches!(e, AppError::Forbidden(m) if m == USER_REQUIRED))
                    as fn(&AppError) -> bool,
            ),
            (
                actor(),
                vec![0; MAX_IMAGE_BYTES + 1],
                |e| matches!(e, AppError::Validation(m) if m == IMAGE_TOO_LARGE),
            ),
            (
                actor(),
                b"%PDF-1.7".to_vec(),
                |e| matches!(e, AppError::Validation(m) if m.contains("JPG, PNG")),
            ),
            (
                actor(),
                png(500, 60),
                |e| matches!(e, AppError::Validation(m) if m.contains("quá nhỏ")),
            ),
        ] {
            let err = svc
                .upload_image(update_grant(), &actor, Uuid::now_v7(), None, bytes)
                .await
                .unwrap_err();
            assert!(check(&err), "{err:?}");
        }
        assert!(svc.storage.public.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn document_upload_detects_type_and_fixes_name_and_title() {
        let svc = service(FakeRepo::default(), FakeStorage::default());
        let item = Uuid::now_v7();
        // Nội dung PDF nhưng tên `.docx` → lưu `.pdf`.
        svc.upload_document(
            update_grant(),
            &actor(),
            item,
            Some("MSDS Glycerin.docx".into()),
            b"%PDF-1.7 noi dung".to_vec(),
            msds_request(),
        )
        .await
        .unwrap();
        let new = svc.repo.documents.lock().unwrap()[0].clone();
        assert_eq!(new.original_name, "MSDS Glycerin.pdf");
        assert_eq!(new.title, "MSDS Glycerin");
        assert_eq!(new.file_name, format!("{}.pdf", new.file_id));
        assert_eq!(new.destination, format!("items/{item}/documents"));
        assert_eq!((new.mime_type, new.size), ("application/pdf", 17));
        assert_eq!(
            (new.version.as_deref(), new.notes.as_deref()),
            (None, Some("bản dịch"))
        );
        let private = svc.storage.private.lock().unwrap().clone();
        assert_eq!(
            private,
            [(
                format!("items/{item}/documents/{}.pdf", new.file_id),
                "application/pdf",
                17
            )]
        );

        // DOCX, tiêu đề do người dùng đặt.
        let mut req = msds_request();
        req.title = Some("  Thành phần v2 ".into());
        svc.upload_document(update_grant(), &actor(), item, None, docx(&[]), req)
            .await
            .unwrap();
        let docs = svc.repo.documents.lock().unwrap();
        assert_eq!(docs[1].title, "Thành phần v2");
        assert_eq!(docs[1].original_name, "tai-lieu.docx");
        assert_eq!(docs[1].mime_type, DocumentKind::Docx.mime_type());
    }

    #[tokio::test]
    async fn bad_documents_never_reach_storage_and_rejected_writes_clean_up() {
        let svc = service(FakeRepo::default(), FakeStorage::default());
        for (bytes, check) in [
            (
                docx(&["word/vbaProject.bin"]),
                (|e: &AppError| matches!(e, AppError::Validation(m) if m.contains("macro")))
                    as fn(&AppError) -> bool,
            ),
            (
                b"<html>".to_vec(),
                |e| matches!(e, AppError::Validation(m) if m.contains("PDF hoặc Word")),
            ),
            (
                vec![b'%'; MAX_DOCUMENT_BYTES + 1],
                |e| matches!(e, AppError::Validation(m) if m == DOCUMENT_TOO_LARGE),
            ),
        ] {
            let err = svc
                .upload_document(
                    update_grant(),
                    &actor(),
                    Uuid::now_v7(),
                    None,
                    bytes,
                    msds_request(),
                )
                .await
                .unwrap_err();
            assert!(check(&err), "{err:?}");
        }
        assert!(svc.storage.private.lock().unwrap().is_empty());

        for (outcome, check) in [
            (
                Ok(DocumentWrite::VendorNotFound),
                (|e: &AppError| matches!(e, AppError::Validation(m) if m == VENDOR_NOT_FOUND))
                    as fn(&AppError) -> bool,
            ),
            (
                Ok(DocumentWrite::VendorInactive),
                |e| matches!(e, AppError::Conflict(m) if m == VENDOR_INACTIVE),
            ),
            (
                Ok(DocumentWrite::ItemNotFound),
                |e| matches!(e, AppError::NotFound(m) if m == ITEM_NOT_FOUND),
            ),
            (Err(()), |e| matches!(e, AppError::Internal(_))),
        ] {
            let repo = FakeRepo {
                document: Some(outcome),
                ..Default::default()
            };
            let svc = service(repo, FakeStorage::default());
            let err = svc
                .upload_document(
                    update_grant(),
                    &actor(),
                    Uuid::now_v7(),
                    None,
                    b"%PDF-1.4".to_vec(),
                    msds_request(),
                )
                .await
                .unwrap_err();
            assert!(check(&err), "{err:?}");
            let uploaded: Vec<String> = svc
                .storage
                .private
                .lock()
                .unwrap()
                .iter()
                .map(|o| o.0.clone())
                .collect();
            assert_eq!(*svc.storage.deleted_private.lock().unwrap(), uploaded);
        }
    }

    #[tokio::test]
    async fn download_signs_a_short_url_inline_for_pdf_attachment_for_word() {
        for (mime, name, prefix) in [
            ("application/pdf", "MSDS Nước.pdf", "inline; "),
            (DocumentKind::Docx.mime_type(), "TDS.docx", "attachment; "),
        ] {
            let repo = FakeRepo {
                found: Some(document_record(mime, name)),
                ..Default::default()
            };
            let svc = service(repo, FakeStorage::default());
            let res = svc
                .download_document(view_grant(), &actor(), Uuid::nil(), Uuid::nil())
                .await
                .unwrap();
            assert!(res.url.contains("X-Amz-Signature"));
            let signed = svc.storage.presigned.lock().unwrap().clone();
            let (key, ttl, content_type, disposition) = &signed[0];
            assert_eq!(
                (key.as_str(), *ttl, content_type.as_str()),
                ("items/x/documents/y.pdf", DOWNLOAD_TTL, mime)
            );
            assert!(disposition.starts_with(prefix), "{disposition}");
            assert!(disposition.contains("filename*=UTF-8''"), "{disposition}");
        }
        let svc = service(FakeRepo::default(), FakeStorage::default());
        let err = svc
            .download_document(view_grant(), &actor(), Uuid::nil(), Uuid::nil())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::NotFound(m) if m == DOCUMENT_NOT_FOUND),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn document_patch_normalizes_text_and_rejects_empty_changes() {
        let svc = service(FakeRepo::default(), FakeStorage::default());
        let parse =
            |v: serde_json::Value| serde_json::from_value::<UpdateItemDocumentRequest>(v).unwrap();
        let actor = actor();
        let update =
            |req| svc.update_document(update_grant(), &actor, Uuid::nil(), Uuid::nil(), req);

        let err = update(parse(serde_json::json!({}))).await.unwrap_err();
        assert!(
            matches!(&err, AppError::Validation(m) if m == NOTHING_TO_UPDATE),
            "{err:?}"
        );
        let err = update(parse(serde_json::json!({"title": "   "})))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Validation(m) if m == DOCUMENT_TITLE_REQUIRED),
            "{err:?}"
        );

        let err = update(parse(
            serde_json::json!({"title": " MSDS ", "version": "", "notes": " x "}),
        ))
        .await
        .unwrap_err();
        assert!(
            matches!(&err, AppError::NotFound(m) if m == DOCUMENT_NOT_FOUND),
            "{err:?}"
        );
        let patches = svc.repo.patches.lock().unwrap();
        assert_eq!(patches[0].title.as_deref(), Some("MSDS"));
        assert_eq!(patches[0].version, Some(None));
        assert_eq!(patches[0].notes, Some(Some("x".into())));
    }
}
