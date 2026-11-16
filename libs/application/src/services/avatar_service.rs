//! Ảnh đại diện của user (bucket public).
//!
//! Upload: xử lý ảnh (CPU, giới hạn số ảnh xử lý cùng lúc) → đưa 2 object lên storage → ghi DB
//! (repo xoá mềm ảnh cũ và hẹn giờ xoá object cũ trong cùng transaction). Ghi DB thất bại →
//! xoá ngay 2 object vừa upload để không để lại file mồ côi.

use domain::{
    repositories::{AvatarRef, AvatarRepo, NewAvatar},
    storage::ObjectStorage,
};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
    dto::avatar::AvatarResponse,
    errors::AppError,
    media::{
        PublicUrls,
        avatar::{self, AvatarImageError, CONTENT_TYPE},
    },
};

/// Kích thước file upload tối đa (API chặn body lớn hơn trước khi tới đây).
pub const MAX_UPLOAD_BYTES: usize = 5 * 1024 * 1024;
pub const AVATAR_NOT_FOUND: &str = "Bạn chưa có ảnh đại diện";
pub const FILE_TOO_LARGE: &str = "Ảnh tối đa 5 MB";
pub const ACCOUNT_INACTIVE: &str = "Tài khoản không còn hoạt động";
const STORAGE_FAILED: &str = "Không lưu được ảnh, vui lòng thử lại sau";
/// Key không bao giờ bị ghi đè (đổi ảnh = key mới) → cache vĩnh viễn ở trình duyệt / CDN.
pub const CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
/// Số ảnh được xử lý cùng lúc: upload dồn dập không chiếm hết CPU của API.
const MAX_CONCURRENT_PROCESSING: usize = 2;

pub struct AvatarService<AR, ST>
where
    AR: AvatarRepo,
    ST: ObjectStorage,
{
    repo: AR,
    storage: ST,
    urls: PublicUrls,
    /// Hẹn giờ xoá object ảnh cũ (giây) — client đang giữ URL cũ vẫn hiện được ảnh.
    cleanup_delay_secs: u32,
    processing: Semaphore,
}

impl<AR, ST> AvatarService<AR, ST>
where
    AR: AvatarRepo,
    ST: ObjectStorage,
{
    pub fn new(repo: AR, storage: ST, urls: PublicUrls, cleanup_delay_secs: u32) -> Self {
        Self {
            repo,
            storage,
            urls,
            cleanup_delay_secs,
            processing: Semaphore::new(MAX_CONCURRENT_PROCESSING),
        }
    }

    pub async fn current(&self, user_id: Uuid) -> Result<Option<AvatarResponse>, AppError> {
        Ok(self
            .repo
            .current(user_id)
            .await?
            .map(|a| AvatarResponse::new(&a, &self.urls)))
    }

    /// `PUT /users/me/avatar`
    pub async fn upload(
        &self,
        user_id: Uuid,
        original_name: Option<String>,
        bytes: Vec<u8>,
    ) -> Result<AvatarResponse, AppError> {
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err(AppError::Validation(FILE_TOO_LARGE.into()));
        }
        let processed = {
            let _permit = self
                .processing
                .acquire()
                .await
                .map_err(|e| AppError::Internal(format!("semaphore xử lý ảnh: {e}")))?;
            tokio::task::spawn_blocking(move || avatar::process(&bytes))
                .await
                .map_err(|e| AppError::Internal(format!("tác vụ xử lý ảnh lỗi: {e}")))?
        }
        .map_err(image_error)?;

        let file_id = Uuid::now_v7();
        let avatar = AvatarRef {
            file_id,
            destination: format!("avatars/{user_id}/{file_id}"),
        };
        let keys = [avatar.main_key(), avatar.thumb_key()];
        let size = processed.main.len() as i64;
        let uploaded = tokio::try_join!(
            self.storage
                .put_public(&keys[0], processed.main, CONTENT_TYPE, CACHE_CONTROL),
            self.storage
                .put_public(&keys[1], processed.thumb, CONTENT_TYPE, CACHE_CONTROL),
        );
        if let Err(e) = uploaded {
            tracing::error!(%user_id, "upload avatar lên storage lỗi: {e}");
            self.discard(&keys).await;
            return Err(AppError::Internal(STORAGE_FAILED.into()));
        }

        let new = NewAvatar {
            file_id,
            destination: avatar.destination.clone(),
            original_name: clean_file_name(original_name),
            mime_type: CONTENT_TYPE,
            size,
            side: processed.main_side as i32,
        };
        match self.repo.replace(user_id, new, self.cleanup_delay_secs).await {
            Ok(true) => {
                tracing::info!(%user_id, %file_id, size, "đã đổi ảnh đại diện");
                Ok(AvatarResponse::new(&avatar, &self.urls))
            }
            Ok(false) => {
                self.discard(&keys).await;
                Err(AppError::Unauthorized(ACCOUNT_INACTIVE.into()))
            }
            Err(e) => {
                self.discard(&keys).await;
                Err(e.into())
            }
        }
    }

    /// `DELETE /users/me/avatar`
    pub async fn remove(&self, user_id: Uuid) -> Result<(), AppError> {
        if !self.repo.remove(user_id, self.cleanup_delay_secs).await? {
            return Err(AppError::NotFound(AVATAR_NOT_FOUND.into()));
        }
        tracing::info!(%user_id, "đã xoá ảnh đại diện");
        Ok(())
    }

    /// Xoá object vừa upload nhưng không dùng được (best-effort; lỗi chỉ ghi log).
    async fn discard(&self, keys: &[String]) {
        if let Err(e) = self.storage.delete_public(keys).await {
            tracing::warn!(?keys, "không xoá được object avatar mồ côi: {e}");
        }
    }
}

fn image_error(e: AvatarImageError) -> AppError {
    match e {
        AvatarImageError::Encode(m) => AppError::Internal(format!("mã hoá avatar: {m}")),
        other => AppError::Validation(other.to_string()),
    }
}

/// Tên file client gửi chỉ để tra cứu: bỏ đường dẫn, ký tự điều khiển; tối đa 255 ký tự.
fn clean_file_name(name: Option<String>) -> String {
    let name = name.unwrap_or_default();
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control())
        .take(255)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "avatar".to_owned()
    } else {
        cleaned.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{repositories::RepoError, storage::StorageError};
    use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};

    use super::*;

    #[derive(Default)]
    struct FakeStorage {
        objects: Mutex<Vec<(String, &'static str, &'static str)>>,
        deleted: Mutex<Vec<String>>,
        /// Ghi object có key chứa chuỗi này → lỗi.
        fail_on: Option<&'static str>,
    }

    impl ObjectStorage for FakeStorage {
        async fn put_public(
            &self,
            key: &str,
            body: Vec<u8>,
            content_type: &'static str,
            cache_control: &'static str,
        ) -> Result<(), StorageError> {
            if self.fail_on.is_some_and(|f| key.contains(f)) {
                return Err(StorageError("storage sập".into()));
            }
            assert!(!body.is_empty());
            self.objects
                .lock()
                .unwrap()
                .push((key.to_owned(), content_type, cache_control));
            Ok(())
        }
        async fn delete_public(&self, keys: &[String]) -> Result<(), StorageError> {
            self.deleted.lock().unwrap().extend(keys.iter().cloned());
            Ok(())
        }
    }

    /// `outcome`: kết quả `replace` (Err = DB lỗi).
    struct FakeRepo {
        outcome: Result<bool, ()>,
        replaced: Mutex<Vec<NewAvatar>>,
        has_avatar: bool,
    }

    impl AvatarRepo for FakeRepo {
        async fn current(&self, _: Uuid) -> Result<Option<AvatarRef>, RepoError> {
            Ok(self.has_avatar.then(|| AvatarRef {
                file_id: Uuid::nil(),
                destination: "avatars/u/f".into(),
            }))
        }
        async fn replace(&self, _: Uuid, avatar: NewAvatar, _: u32) -> Result<bool, RepoError> {
            self.replaced.lock().unwrap().push(avatar);
            self.outcome
                .map_err(|()| RepoError::Unexpected(Box::new(std::io::Error::other("db"))))
        }
        async fn remove(&self, _: Uuid, _: u32) -> Result<bool, RepoError> {
            Ok(self.has_avatar)
        }
    }

    fn service(outcome: Result<bool, ()>, storage: FakeStorage) -> AvatarService<FakeRepo, FakeStorage> {
        AvatarService::new(
            FakeRepo {
                outcome,
                replaced: Mutex::new(vec![]),
                has_avatar: false,
            },
            storage,
            PublicUrls::new("https://cdn.test"),
            3600,
        )
    }

    fn png(side: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(side, side, Rgba([10, 120, 200, 255]));
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&img, side, side, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    #[tokio::test]
    async fn upload_puts_two_immutable_jpegs_then_records_file() {
        let svc = service(Ok(true), FakeStorage::default());
        let user = Uuid::now_v7();
        let res = svc.upload(user, Some("C:\\Ảnh\\chân dung.png".into()), png(600)).await.unwrap();

        let objects = svc.storage.objects.lock().unwrap().clone();
        assert_eq!(objects.len(), 2);
        assert!(objects.iter().all(|(_, ct, cc)| *ct == "image/jpeg" && *cc == CACHE_CONTROL));
        let replaced = svc.repo.replaced.lock().unwrap();
        let new = &replaced[0];
        assert_eq!(new.destination, format!("avatars/{user}/{}", new.file_id));
        assert_eq!((new.side, new.original_name.as_str()), (512, "chân dung.png"));
        assert_eq!(res.url, format!("https://cdn.test/{}/512.jpg", new.destination));
        assert_eq!(res.thumbnail_url, format!("https://cdn.test/{}/128.jpg", new.destination));
        assert!(svc.storage.deleted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn failed_db_write_or_inactive_user_removes_uploaded_objects() {
        for (outcome, unauthorized) in [(Err(()), false), (Ok(false), true)] {
            let svc = service(outcome, FakeStorage::default());
            let err = svc.upload(Uuid::now_v7(), None, png(300)).await.unwrap_err();
            assert_eq!(matches!(err, AppError::Unauthorized(_)), unauthorized, "{err:?}");
            let uploaded: Vec<String> =
                svc.storage.objects.lock().unwrap().iter().map(|o| o.0.clone()).collect();
            let mut deleted = svc.storage.deleted.lock().unwrap().clone();
            deleted.sort();
            let mut uploaded_sorted = uploaded.clone();
            uploaded_sorted.sort();
            assert_eq!(deleted, uploaded_sorted);
        }
    }

    #[tokio::test]
    async fn storage_failure_cleans_up_and_skips_db() {
        let svc = service(
            Ok(true),
            FakeStorage {
                fail_on: Some("128.jpg"),
                ..Default::default()
            },
        );
        let err = svc.upload(Uuid::now_v7(), None, png(300)).await.unwrap_err();
        assert!(matches!(&err, AppError::Internal(m) if m == STORAGE_FAILED), "{err:?}");
        assert!(svc.repo.replaced.lock().unwrap().is_empty());
        assert_eq!(svc.storage.deleted.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn rejects_bad_images_and_oversized_files_before_storage() {
        let svc = service(Ok(true), FakeStorage::default());
        let err = svc.upload(Uuid::now_v7(), None, b"not an image".to_vec()).await.unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m.contains("JPG, PNG")), "{err:?}");
        let err = svc
            .upload(Uuid::now_v7(), None, vec![0; MAX_UPLOAD_BYTES + 1])
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == FILE_TOO_LARGE), "{err:?}");
        assert!(svc.storage.objects.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn remove_without_avatar_is_not_found() {
        let svc = service(Ok(true), FakeStorage::default());
        let err = svc.remove(Uuid::now_v7()).await.unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == AVATAR_NOT_FOUND), "{err:?}");
        assert!(svc.current(Uuid::now_v7()).await.unwrap().is_none());
    }

    #[test]
    fn file_name_is_reduced_to_a_safe_base_name() {
        assert_eq!(clean_file_name(Some("../../etc/passwd".into())), "passwd");
        assert_eq!(clean_file_name(Some("a\u{0}b\r\n.png".into())), "ab.png");
        assert_eq!(clean_file_name(Some("   ".into())), "avatar");
        assert_eq!(clean_file_name(None), "avatar");
        assert_eq!(clean_file_name(Some("x".repeat(300))).chars().count(), 255);
    }
}
