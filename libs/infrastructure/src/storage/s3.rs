//! Adapter `ObjectStorage` qua API S3: Cloudflare R2 (production) hoặc emulator (Floci) khi dev.

use aws_sdk_s3::{
    Client,
    config::{
        BehaviorVersion, Builder, Credentials, Region, RequestChecksumCalculation,
        ResponseChecksumValidation,
    },
    error::DisplayErrorContext,
    primitives::ByteStream,
};
use domain::storage::{ObjectStorage, StorageError};
use shared::config::StorageConfig;

#[derive(Clone)]
pub struct S3Storage {
    client: Client,
    public_bucket: String,
}

fn storage_error(action: &str, e: impl std::error::Error) -> StorageError {
    StorageError(format!("{action}: {}", DisplayErrorContext(e)))
}

impl S3Storage {
    pub fn new(cfg: &StorageConfig) -> Self {
        let credentials = Credentials::new(
            &cfg.access_key_id,
            &cfg.secret_access_key,
            None,
            None,
            "erp-storage-config",
        );
        let conf = Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .endpoint_url(&cfg.endpoint)
            .region(Region::new(cfg.region.clone()))
            .credentials_provider(credentials)
            // Path-style (`endpoint/bucket/key`): emulator không có DNS cho virtual-host; R2 hỗ trợ cả hai.
            .force_path_style(true)
            // SDK mới mặc định gửi checksum CRC cho mọi request; R2/emulator có thể chưa hỗ trợ đủ.
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
            .response_checksum_validation(ResponseChecksumValidation::WhenRequired)
            .build();
        Self {
            client: Client::from_conf(conf),
            public_bucket: cfg.public_bucket.clone(),
        }
    }

    /// Tạo bucket public nếu chưa có (dev / emulator). `true` = vừa tạo.
    /// Production (R2): bucket tạo trên dashboard, token chỉ có quyền đọc/ghi object.
    pub async fn ensure_public_bucket(&self) -> Result<bool, StorageError> {
        match self.client.head_bucket().bucket(&self.public_bucket).send().await {
            Ok(_) => Ok(false),
            Err(e) if e.as_service_error().is_some_and(|se| se.is_not_found()) => {
                self.client
                    .create_bucket()
                    .bucket(&self.public_bucket)
                    .send()
                    .await
                    .map_err(|e| storage_error("tạo bucket", e))?;
                Ok(true)
            }
            Err(e) => Err(storage_error("kiểm tra bucket", e)),
        }
    }
}

impl ObjectStorage for S3Storage {
    async fn put_public(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &'static str,
        cache_control: &'static str,
    ) -> Result<(), StorageError> {
        self.client
            .put_object()
            .bucket(&self.public_bucket)
            .key(key)
            .body(ByteStream::from(body))
            .content_type(content_type)
            .cache_control(cache_control)
            .send()
            .await
            .map_err(|e| storage_error("ghi file", e))?;
        Ok(())
    }

    /// Xoá từng object (DeleteObject) thay vì DeleteObjects: mỗi lần chỉ vài key, và DeleteObjects
    /// bắt buộc checksum — điểm R2 và các emulator hay khác nhau. Key không tồn tại → S3 vẫn 204.
    async fn delete_public(&self, keys: &[String]) -> Result<(), StorageError> {
        for key in keys {
            self.client
                .delete_object()
                .bucket(&self.public_bucket)
                .key(key)
                .send()
                .await
                .map_err(|e| storage_error("xoá file", e))?;
        }
        Ok(())
    }
}
