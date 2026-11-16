//! Adapter S3 trên storage thật (Floci khi dev, có thể trỏ R2 để smoke test trước production).
//! Bỏ qua nếu chưa cấu hình `STORAGE_*`.
//! Chạy: set -a; . ./.env; set +a; cargo test -p infrastructure --test s3_storage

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
    storage.ensure_public_bucket().await.unwrap();
    assert!(!storage.ensure_public_bucket().await.unwrap(), "gọi lại không tạo nữa");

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
