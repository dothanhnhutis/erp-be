//! Adapter S3 trên storage thật (Floci khi dev, có thể trỏ R2 để smoke test trước production).
//! Bỏ qua nếu chưa cấu hình `STORAGE_*`.
//! Chạy: set -a; . ./.env; set +a; cargo test -p infrastructure --test s3_storage

use std::time::Duration;

use domain::storage::ObjectStorage;
use infrastructure::storage::s3::S3Storage;
use shared::config::StorageConfig;
use uuid::Uuid;

const CACHE: &str = "public, max-age=31536000, immutable";

#[tokio::test]
async fn public_object_is_readable_anonymously_until_deleted() {
    let Ok(cfg) = StorageConfig::from_env() else {
        eprintln!("bỏ qua: chưa cấu hình STORAGE_*");
        return;
    };
    let storage = S3Storage::new(&cfg);
    storage.ensure_buckets().await.unwrap();
    assert!(
        storage.ensure_buckets().await.unwrap().is_empty(),
        "gọi lại không tạo nữa"
    );

    let key = format!("test/{}/512.jpg", Uuid::now_v7());
    storage
        .put_public(&key, b"anh gia".to_vec(), "image/jpeg", CACHE)
        .await
        .unwrap();

    let url = format!("{}/{key}", cfg.public_base_url);
    // Không gửi chữ ký / credential: đọc như trình duyệt.
    let resp = reqwest::get(&url).await.unwrap();
    assert_eq!(resp.status(), 200, "{url}");
    assert_eq!(resp.headers()["content-type"], "image/jpeg");
    assert_eq!(resp.headers()["cache-control"], CACHE);
    assert_eq!(resp.bytes().await.unwrap().as_ref(), b"anh gia");

    storage
        .delete_public(&[key.clone(), format!("test/{}/khong-co.jpg", Uuid::now_v7())])
        .await
        .unwrap();
    assert_eq!(reqwest::get(&url).await.unwrap().status(), 404);
}

#[tokio::test]
async fn private_object_is_read_through_presigned_url_with_overridden_headers() {
    let Ok(cfg) = StorageConfig::from_env() else {
        eprintln!("bỏ qua: chưa cấu hình STORAGE_*");
        return;
    };
    let storage = S3Storage::new(&cfg);
    storage.ensure_buckets().await.unwrap();

    let key = format!("test/{}.pdf", Uuid::now_v7());
    let body = b"%PDF-1.7 tai lieu gia".to_vec();
    storage
        .put_private(&key, body.clone(), "application/pdf")
        .await
        .unwrap();

    let disposition =
        "inline; filename=\"MSDS.pdf\"; filename*=UTF-8''MSDS%20N%C6%B0%E1%BB%9Bc.pdf";
    let before = chrono::Utc::now();
    let signed = storage
        .presign_private_get(
            &key,
            Duration::from_secs(300),
            "application/pdf",
            disposition,
        )
        .await
        .unwrap();
    let ttl = signed.expires_at - before;
    assert!(
        ttl.num_seconds() >= 299 && ttl.num_seconds() <= 301,
        "{ttl:?}"
    );
    assert!(signed.url.contains("X-Amz-Signature="), "{}", signed.url);

    let resp = reqwest::get(&signed.url).await.unwrap();
    assert_eq!(resp.status(), 200, "{}", signed.url);
    assert_eq!(resp.headers()["content-type"], "application/pdf");
    assert_eq!(resp.headers()["content-disposition"], disposition);
    assert_eq!(resp.bytes().await.unwrap().as_ref(), body.as_slice());

    // Object private không nằm trong bucket public.
    let public = format!("{}/{key}", cfg.public_base_url);
    assert_eq!(reqwest::get(&public).await.unwrap().status(), 404);

    storage
        .delete_private(std::slice::from_ref(&key))
        .await
        .unwrap();
    let signed = storage
        .presign_private_get(
            &key,
            Duration::from_secs(60),
            "application/pdf",
            "attachment",
        )
        .await
        .unwrap();
    assert_eq!(reqwest::get(&signed.url).await.unwrap().status(), 404);
}
