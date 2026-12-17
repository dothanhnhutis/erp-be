use std::time::{Duration, SystemTime};

use aws_sdk_s3::{
    Client,
    config::{
        BehaviorVersion, Builder, Credentials, Region, RequestChecksumCalculation,
        ResponseChecksumValidation,
    },
    error::DisplayErrorContext,
    presigning::PresigningConfig,
    primitives::ByteStream,
};
use domain::storage::{ObjectStorage, PresignedUrl, StorageError};
use shared::config::StorageConfig;
use sqlx::types::chrono::{DateTime, Utc};

#[derive(Clone)]
pub struct S3Storage {
    client: Client,
    link_client: Client,
    public_bucket: String,
    private_bucket: String,
}

fn storage_error(action: &str, e: impl std::error::Error) -> StorageError {
    StorageError(format!("{action}: {}", DisplayErrorContext(e)))
}

fn client_for(cfg: &StorageConfig, endpoint: &str) -> Client {
    let credentials = Credentials::new(
        &cfg.access_key_id,
        &cfg.secret_access_key,
        None,
        None,
        "erp-storage-config",
    );
    Client::from_conf(
        Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .endpoint_url(endpoint)
            .region(Region::new(cfg.region.clone()))
            .credentials_provider(credentials)
            .force_path_style(true)
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired)
            .response_checksum_validation(ResponseChecksumValidation::WhenRequired)
            .build(),
    )
}

fn public_read_policy(bucket: &str) -> String {
    serde_json::json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "PublicRead",
            "Effect": "Allow",
            "Principal": "*",
            "Action": ["s3:GetObject"],
            "Resource": [format!("arn:aws:s3:::{bucket}/*")],
        }],
    })
    .to_string()
}

impl S3Storage {
    pub fn new(cfg: &StorageConfig) -> Self {
        let client = client_for(cfg, &cfg.endpoint);
        let link_client = match &cfg.public_endpoint {
            Some(endpoint) => client_for(cfg, endpoint),
            None => client.clone(),
        };
        Self {
            client,
            link_client,
            public_bucket: cfg.public_bucket.clone(),
            private_bucket: cfg.private_bucket.clone(),
        }
    }

    pub async fn ensure_buckets(&self) -> Result<Vec<String>, StorageError> {
        let mut created = Vec::new();
        for bucket in [&self.public_bucket, &self.private_bucket] {
            if self.ensure_bucket(bucket).await? {
                created.push(bucket.clone());
            }
        }
        if created.contains(&self.public_bucket) {
            self.client
                .put_bucket_policy()
                .bucket(&self.public_bucket)
                .policy(public_read_policy(&self.public_bucket))
                .send()
                .await
                .map_err(|e| storage_error("mở quyền đọc bucket công khai", e))?;
        }
        Ok(created)
    }

    async fn ensure_bucket(&self, bucket: &str) -> Result<bool, StorageError> {
        match self.client.head_bucket().bucket(bucket).send().await {
            Ok(_) => Ok(false),
            Err(e) if e.as_service_error().is_some_and(|se| se.is_not_found()) => {
                self.client
                    .create_bucket()
                    .bucket(bucket)
                    .send()
                    .await
                    .map_err(|e| storage_error("tạo bucket", e))?;
                Ok(true)
            }
            Err(e) => Err(storage_error("kiểm tra bucket", e)),
        }
    }

    async fn delete_objects(&self, bucket: &str, keys: &[String]) -> Result<(), StorageError> {
        for key in keys {
            self.client
                .delete_object()
                .bucket(bucket)
                .key(key)
                .send()
                .await
                .map_err(|e| storage_error("xoá file", e))?;
        }
        Ok(())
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

    async fn delete_public(&self, keys: &[String]) -> Result<(), StorageError> {
        self.delete_objects(&self.public_bucket, keys).await
    }

    async fn put_private(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &'static str,
    ) -> Result<(), StorageError> {
        self.client
            .put_object()
            .bucket(&self.private_bucket)
            .key(key)
            .body(ByteStream::from(body))
            .content_type(content_type)
            .send()
            .await
            .map_err(|e| storage_error("ghi file", e))?;
        Ok(())
    }

    async fn get_private(&self, key: &str) -> Result<Vec<u8>, StorageError> {
        let object = self
            .client
            .get_object()
            .bucket(&self.private_bucket)
            .key(key)
            .send()
            .await
            .map_err(|e| storage_error("đọc file", e))?;
        let body = object
            .body
            .collect()
            .await
            .map_err(|e| storage_error("đọc nội dung file", e))?;
        Ok(body.to_vec())
    }

    async fn delete_private(&self, keys: &[String]) -> Result<(), StorageError> {
        self.delete_objects(&self.private_bucket, keys).await
    }

    async fn presign_private_get(
        &self,
        key: &str,
        ttl: Duration,
        content_type: &str,
        content_disposition: &str,
    ) -> Result<PresignedUrl, StorageError> {
        let start = SystemTime::now();
        let config = PresigningConfig::builder()
            .start_time(start)
            .expires_in(ttl)
            .build()
            .map_err(|e| storage_error("cấu hình URL ký", e))?;
        let request = self
            .link_client
            .get_object()
            .bucket(&self.private_bucket)
            .key(key)
            .response_content_type(content_type)
            .response_content_disposition(content_disposition)
            .presigned(config)
            .await
            .map_err(|e| storage_error("ký URL tải file", e))?;
        Ok(PresignedUrl {
            url: request.uri().to_owned(),
            expires_at: DateTime::<Utc>::from(start + ttl),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(public_endpoint: Option<&str>) -> StorageConfig {
        StorageConfig {
            endpoint: "http://storage:7070".into(),
            public_endpoint: public_endpoint.map(Into::into),
            region: "us-east-1".into(),
            access_key_id: "khoa".into(),
            secret_access_key: "bi-mat".into(),
            public_bucket: "erp-public".into(),
            public_base_url: "https://erp.example.com/erp-public".into(),
            private_bucket: "erp-private".into(),
        }
    }

    async fn link(public_endpoint: Option<&str>) -> String {
        S3Storage::new(&config(public_endpoint))
            .presign_private_get(
                "coa/a.pdf",
                Duration::from_secs(60),
                "application/pdf",
                "inline",
            )
            .await
            .unwrap()
            .url
    }

    #[tokio::test]
    async fn signed_links_use_the_public_endpoint_when_set() {
        assert!(
            link(Some("https://erp.example.com"))
                .await
                .starts_with("https://erp.example.com/erp-private/coa/a.pdf?")
        );
        assert!(
            link(None)
                .await
                .starts_with("http://storage:7070/erp-private/coa/a.pdf?")
        );
    }
}
