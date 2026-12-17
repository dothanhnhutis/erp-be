use std::time::Duration;

use chrono::{DateTime, Utc};

#[derive(Debug, thiserror::Error)]
#[error("lưu trữ file lỗi: {0}")]
pub struct StorageError(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresignedUrl {
    pub url: String,
    pub expires_at: DateTime<Utc>,
}

pub trait ObjectStorage: Send + Sync {
    fn put_public(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &'static str,
        cache_control: &'static str,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn delete_public(
        &self,
        keys: &[String],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn put_private(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &'static str,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn get_private(&self, key: &str) -> impl Future<Output = Result<Vec<u8>, StorageError>> + Send;

    fn delete_private(
        &self,
        keys: &[String],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn presign_private_get(
        &self,
        key: &str,
        ttl: Duration,
        content_type: &str,
        content_disposition: &str,
    ) -> impl Future<Output = Result<PresignedUrl, StorageError>> + Send;
}
