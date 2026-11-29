//! Port lưu trữ file (outbound). Adapter S3 (Cloudflare R2 / emulator) ở tầng infrastructure.
//!
//! - Bucket public (avatar, ảnh hàng hoá): ai có URL cũng đọc được, nên key phải khó đoán và
//!   không bao giờ ghi đè (đổi ảnh = key mới).
//! - Bucket private (tài liệu hàng hoá): không có URL công khai, chỉ đọc qua URL ký tạm thời.

use std::time::Duration;

use chrono::{DateTime, Utc};

#[derive(Debug, thiserror::Error)]
#[error("lưu trữ file lỗi: {0}")]
pub struct StorageError(pub String);

/// URL đọc object private, hết hạn lúc `expires_at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresignedUrl {
    pub url: String,
    pub expires_at: DateTime<Utc>,
}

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

    /// Ghi object vào bucket private.
    fn put_private(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &'static str,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Xoá các object khỏi bucket private; object không tồn tại coi như đã xoá.
    fn delete_private(
        &self,
        keys: &[String],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// URL GET ký sẵn cho object private, sống `ttl`. Response trả `Content-Type` và
    /// `Content-Disposition` theo tham số (không theo metadata lúc upload).
    fn presign_private_get(
        &self,
        key: &str,
        ttl: Duration,
        content_type: &str,
        content_disposition: &str,
    ) -> impl Future<Output = Result<PresignedUrl, StorageError>> + Send;
}
