//! Port lưu trữ file (outbound). Adapter S3 (Cloudflare R2 / emulator) ở tầng infrastructure.
//!
//! Hiện chỉ có bucket public (avatar): ai có URL cũng đọc được, nên key phải khó đoán và
//! không bao giờ ghi đè (đổi ảnh = key mới). File private (hồ sơ, chứng từ) sau này thêm
//! `put_private` / `presign_get` trên bucket riêng.

#[derive(Debug, thiserror::Error)]
#[error("lưu trữ file lỗi: {0}")]
pub struct StorageError(pub String);

pub trait ObjectStorage: Send + Sync {
    /// Ghi object vào bucket public.
    fn put_public(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &'static str,
        cache_control: &'static str,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Xoá các object khỏi bucket public; object không tồn tại coi như đã xoá.
    fn delete_public(&self, keys: &[String])
    -> impl Future<Output = Result<(), StorageError>> + Send;
}
