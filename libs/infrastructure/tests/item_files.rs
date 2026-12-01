//! Ảnh + tài liệu của hàng hoá: ảnh chính duy nhất, giới hạn số ảnh, bản hiện hành theo
//! (loại, NCC), luật NCC, job xoá object khi gỡ file / xoá hàng hoá, chặn xoá NCC có tài liệu.
//! Chạy: cargo test -p infrastructure --test item_files  (cần DATABASE_URL)

use std::collections::HashMap;

use chrono::NaiveDate;
use domain::{
    entities::{
        item::{ItemRecord, ItemType},
        item_file::{DocType, ItemDocumentRecord},
    },
    pagination::PageRequest,
    repositories::{
        RepoError,
        item::{ItemCreate, ItemDeletion, ItemFilter, ItemRepo, NewItem},
        item_file::{
            CHK_ITEM_DOCUMENTS_EXPIRES_ON, DocumentWrite, ImageWrite, ItemDocumentFilter,
            ItemDocumentPatch, ItemFileRepo, MAX_IMAGES_PER_ITEM, NewItemDocument, NewItemImage,
        },
        purchasing::{NewVendor, VendorDeletion, VendorPatch, VendorRepo},
    },
};
use infrastructure::{
    repositories::{
        catalog::{item::PgItemRepo, item_file::PgItemFileRepo},
        purchasing::vendor::PgVendorRepo,
    },
    seed::system::sync_system,
};
use sqlx::PgPool;
use uuid::Uuid;

struct Fx {
    pool: PgPool,
    files: PgItemFileRepo,
    items: PgItemRepo,
    vendors: PgVendorRepo,
    user: Uuid,
    kg: Uuid,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user = sqlx::query_scalar(
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('kho@test.vn', 'kho', 'ACTIVE', 'x') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let kg = sqlx::query_scalar("SELECT id FROM uoms WHERE code = 'KG'")
            .fetch_one(&pool)
            .await
            .unwrap();
        Self {
            files: PgItemFileRepo::new(pool.clone()),
            items: PgItemRepo::new(pool.clone()),
            vendors: PgVendorRepo::new(pool.clone()),
            pool,
            user,
            kg,
        }
    }

    fn actor(&self) -> String {
        self.user.to_string()
    }

    async fn item(&self, code: &str) -> ItemRecord {
        let new = NewItem {
            code: code.into(),
            name: format!("Hàng {code}"),
            alias: None,
            item_type: ItemType::RawMaterial,
            base_uom_id: self.kg,
            is_lot_managed: true,
            requires_qc: true,
            is_stock_tracked: true,
            stock_levels: Default::default(),
        };
        match self.items.create(new, "TEST").await.unwrap() {
            ItemCreate::Done(r) => *r,
            other => panic!("{other:?}"),
        }
    }

    async fn vendor(&self, code: &str) -> Uuid {
        let new = NewVendor {
            code: code.into(),
            name: format!("NCC {code}"),
            ..Default::default()
        };
        self.vendors.create(new, "TEST").await.unwrap().id
    }

    async fn add_image(&self, item_id: Uuid) -> ImageWrite {
        let file_id = Uuid::now_v7();
        let image = NewItemImage {
            file_id,
            destination: format!("items/{item_id}/images/{file_id}"),
            original_name: "anh.png".into(),
            mime_type: "image/jpeg",
            size: 1234,
            width: 1600,
            height: 900,
        };
        self.files
            .add_image(item_id, image, self.user)
            .await
            .unwrap()
    }

    async fn image(&self, item_id: Uuid) -> Uuid {
        match self.add_image(item_id).await {
            ImageWrite::Done(r) => r.image.file_id,
            other => panic!("{other:?}"),
        }
    }

    async fn add_document(
        &self,
        item_id: Uuid,
        doc_type: DocType,
        vendor_id: Option<Uuid>,
        issued_on: Option<&str>,
    ) -> DocumentWrite {
        let file_id = Uuid::now_v7();
        let document = NewItemDocument {
            file_id,
            destination: format!("items/{item_id}/documents"),
            file_name: format!("{file_id}.pdf"),
            original_name: "MSDS.pdf".into(),
            mime_type: "application/pdf",
            size: 4321,
            doc_type,
            vendor_id,
            title: format!("{} {}", doc_type.as_str(), issued_on.unwrap_or("-")),
            version: Some("Rev. 1".into()),
            issued_on: issued_on.map(date),
            expires_on: None,
            notes: None,
        };
        self.files
            .add_document(item_id, document, self.user)
            .await
            .unwrap()
    }

    async fn document(
        &self,
        item_id: Uuid,
        doc_type: DocType,
        vendor_id: Option<Uuid>,
        issued_on: Option<&str>,
    ) -> ItemDocumentRecord {
        match self
            .add_document(item_id, doc_type, vendor_id, issued_on)
            .await
        {
            DocumentWrite::Done(r) => *r,
            other => panic!("{other:?}"),
        }
    }

    async fn primaries(&self, item_id: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar("SELECT file_id FROM item_images WHERE item_id = $1 AND is_primary")
            .bind(item_id)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// (keys, giây còn lại tới lúc xoá) của các job xoá object theo topic.
    async fn delete_jobs(&self, topic: &str) -> Vec<(Vec<String>, i64)> {
        let rows: Vec<(serde_json::Value, i64)> = sqlx::query_as(
            "SELECT payload, EXTRACT(EPOCH FROM available_at - NOW())::BIGINT FROM outbox_events \
             WHERE topic = $1 ORDER BY id",
        )
        .bind(topic)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        rows.into_iter()
            .map(|(payload, secs)| {
                let keys = payload["keys"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|k| k.as_str().unwrap().to_owned())
                    .collect();
                (keys, secs)
            })
            .collect()
    }

    async fn deleted_files(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM files WHERE deleted_at IS NOT NULL")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn images_have_one_primary_a_limit_and_retire_their_objects(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let item = fx.item("GLY").await;
    let other = fx.item("ETH").await;
    assert_eq!(fx.files.images(item.id).await.unwrap(), Some(vec![]));
    assert_eq!(fx.files.images(Uuid::now_v7()).await.unwrap(), None);
    assert_eq!(fx.add_image(Uuid::now_v7()).await, ImageWrite::ItemNotFound);

    // Ảnh đầu tiên tự thành ảnh chính; ảnh sau thì không.
    let first = fx.image(item.id).await;
    let second = fx.image(item.id).await;
    assert_eq!(fx.primaries(item.id).await, [first]);
    let detail = fx.items.find(item.id).await.unwrap().unwrap();
    assert_eq!(
        detail.item.primary_image.as_ref().map(|i| i.file_id),
        Some(first)
    );
    assert_eq!(
        detail.item.primary_image.unwrap().main_key(),
        format!("items/{}/images/{first}/main.jpg", item.id)
    );
    let order: Vec<Uuid> = detail.images.iter().map(|i| i.image.file_id).collect();
    assert_eq!(order, [first, second]);
    assert_eq!(detail.images[0].uploaded_by.id, fx.user);

    // Đổi ảnh chính; ảnh của hàng khác / không tồn tại → None.
    let primary = fx
        .files
        .set_primary_image(item.id, second, &fx.actor())
        .await
        .unwrap();
    assert!(primary.is_some_and(|r| r.is_primary && r.image.file_id == second));
    assert_eq!(fx.primaries(item.id).await, [second]);
    assert!(
        fx.files
            .set_primary_image(other.id, second, &fx.actor())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        fx.files
            .set_primary_image(item.id, Uuid::now_v7(), &fx.actor())
            .await
            .unwrap()
            .is_none()
    );
    // Đặt lại đúng ảnh đang là ảnh chính: không lỗi.
    assert!(
        fx.files
            .set_primary_image(item.id, second, &fx.actor())
            .await
            .unwrap()
            .is_some()
    );
    let filter = ItemFilter {
        q: Some("GLY".into()),
        item_type: None,
        base_uom_id: None,
        is_lot_managed: None,
        requires_qc: None,
        is_stock_tracked: None,
        is_active: None,
        sort: vec![],
    };
    let page = PageRequest {
        page: 1,
        page_size: 10,
    };
    let listed = fx.items.list(&filter, page).await.unwrap();
    assert_eq!(
        listed.items[0].primary_image.as_ref().map(|i| i.file_id),
        Some(second)
    );

    // DB chặn ảnh chính thứ hai.
    let err = sqlx::query("UPDATE item_images SET is_primary = TRUE WHERE file_id = $1")
        .bind(first)
        .execute(&fx.pool)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("uq_item_images_one_primary"),
        "{err}"
    );

    // Xoá ảnh chính → ảnh còn lại lên thay, object hẹn xoá sau ~1 giờ.
    assert!(
        fx.files
            .delete_image(item.id, second, &fx.actor())
            .await
            .unwrap()
    );
    assert!(
        !fx.files
            .delete_image(item.id, second, &fx.actor())
            .await
            .unwrap()
    );
    assert!(
        !fx.files
            .delete_image(other.id, first, &fx.actor())
            .await
            .unwrap()
    );
    assert_eq!(fx.primaries(item.id).await, [first]);
    let jobs = fx.delete_jobs("storage.delete_public").await;
    let dir = format!("items/{}/images/{second}", item.id);
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        jobs[0].0,
        [format!("{dir}/main.jpg"), format!("{dir}/thumb.jpg")]
    );
    assert!((3590..=3600).contains(&jobs[0].1), "{}", jobs[0].1);
    assert_eq!(fx.deleted_files().await, 1);

    // Tối đa 10 ảnh; ảnh bị từ chối không để lại dòng `files`.
    for _ in 1..MAX_IMAGES_PER_ITEM {
        fx.image(item.id).await;
    }
    let files_before: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(fx.add_image(item.id).await, ImageWrite::TooMany);
    let files_after: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(files_before, files_after);
    // Hàng khác không bị tính chung.
    assert!(matches!(fx.add_image(other.id).await, ImageWrite::Done(r) if r.is_primary));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn concurrent_uploads_make_exactly_one_primary(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let item = fx.item("CHAI").await;
    let results = futures_join(&fx, item.id, 6).await;
    assert!(
        results.iter().all(|r| matches!(r, ImageWrite::Done(_))),
        "{results:?}"
    );
    assert_eq!(fx.primaries(item.id).await.len(), 1);
}

/// Chạy `n` lần thêm ảnh song song trên các kết nối khác nhau của pool.
async fn futures_join(fx: &Fx, item_id: Uuid, n: usize) -> Vec<ImageWrite> {
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..n {
        let repo = fx.files.clone();
        let user = fx.user;
        set.spawn(async move {
            let file_id = Uuid::now_v7();
            let image = NewItemImage {
                file_id,
                destination: format!("items/{item_id}/images/{file_id}"),
                original_name: "anh.png".into(),
                mime_type: "image/jpeg",
                size: 1,
                width: 200,
                height: 200,
            };
            repo.add_image(item_id, image, user).await.unwrap()
        });
    }
    set.join_all().await
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn documents_keep_history_and_mark_the_current_version(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let item = fx.item("GLY").await;
    let other = fx.item("ETH").await;
    let v = fx.vendor("V1").await;
    let v2 = fx.vendor("V2").await;

    let msds_2025 = fx
        .document(item.id, DocType::Msds, Some(v), Some("2025-01-01"))
        .await;
    let msds_2026 = fx
        .document(item.id, DocType::Msds, Some(v), Some("2026-01-01"))
        .await;
    // Upload bù bản cũ hơn: không chiếm chỗ bản hiện hành.
    let msds_2024 = fx
        .document(item.id, DocType::Msds, Some(v), Some("2024-06-01"))
        .await;
    let msds_v2 = fx
        .document(item.id, DocType::Msds, Some(v2), Some("2020-01-01"))
        .await;
    let msds_internal = fx.document(item.id, DocType::Msds, None, None).await;
    let halal = fx
        .document(item.id, DocType::Certificate, Some(v), Some("2025-03-01"))
        .await;
    let iso = fx
        .document(item.id, DocType::Certificate, Some(v), Some("2026-02-01"))
        .await;
    let tds = fx.document(item.id, DocType::Tds, None, None).await;
    fx.document(other.id, DocType::Msds, Some(v), Some("2030-01-01"))
        .await;

    let all = fx
        .files
        .documents(item.id, &ItemDocumentFilter::default())
        .await
        .unwrap()
        .unwrap();
    let current: HashMap<Uuid, bool> = all.iter().map(|d| (d.file_id, d.is_current)).collect();
    for (doc, expected) in [
        (&msds_2026, true),
        (&msds_2025, false),
        (&msds_2024, false),
        (&msds_v2, true),
        (&msds_internal, true),
        (&halal, true),
        (&iso, true),
        (&tds, true),
    ] {
        assert_eq!(current[&doc.file_id], expected, "{}", doc.title);
    }
    // Ghi xong trả về trạng thái tính trên mọi tài liệu của hàng (bản 2024 vừa thêm ≠ hiện hành).
    assert!(!msds_2024.is_current && msds_2026.is_current);
    // Thứ tự: MSDS (không NCC trước, rồi theo mã NCC; bản hiện hành trước) → TDS → CERTIFICATE.
    let order: Vec<Uuid> = all.iter().map(|d| d.file_id).collect();
    assert_eq!(
        order,
        [
            msds_internal.file_id,
            msds_2026.file_id,
            msds_2025.file_id,
            msds_2024.file_id,
            msds_v2.file_id,
            tds.file_id,
            iso.file_id,
            halal.file_id,
        ]
    );
    assert_eq!(all[1].vendor.as_ref().map(|x| x.id), Some(v));
    assert_eq!(
        all[1].key,
        format!("items/{}/documents/{}.pdf", item.id, msds_2026.file_id)
    );
    assert_eq!(all[1].uploaded_by.id, fx.user);

    let filtered = |filter: ItemDocumentFilter| {
        let files = fx.files.clone();
        async move {
            files
                .documents(item.id, &filter)
                .await
                .unwrap()
                .unwrap()
                .into_iter()
                .map(|d| d.file_id)
                .collect::<Vec<_>>()
        }
    };
    let current_only = filtered(ItemDocumentFilter {
        current_only: true,
        ..Default::default()
    })
    .await;
    assert_eq!(current_only.len(), 6);
    assert!(!current_only.contains(&msds_2025.file_id));
    let of_v2 = filtered(ItemDocumentFilter {
        vendor_id: Some(v2),
        ..Default::default()
    })
    .await;
    assert_eq!(of_v2, [msds_v2.file_id]);
    let tds_only = filtered(ItemDocumentFilter {
        doc_type: Some(DocType::Tds),
        ..Default::default()
    })
    .await;
    assert_eq!(tds_only, [tds.file_id]);
    assert!(
        fx.files
            .documents(Uuid::now_v7(), &ItemDocumentFilter::default())
            .await
            .unwrap()
            .is_none()
    );

    // find_document tính bản hiện hành trên mọi tài liệu, không chỉ dòng tìm.
    let found = fx
        .files
        .find_document(item.id, msds_2025.file_id)
        .await
        .unwrap()
        .unwrap();
    assert!(!found.is_current);
    assert!(
        fx.files
            .find_document(other.id, msds_2025.file_id)
            .await
            .unwrap()
            .is_none()
    );

    // Xoá bản hiện hành → bản 2025 lên thay; object hẹn xoá sau ~10 phút.
    assert!(
        fx.files
            .delete_document(item.id, msds_2026.file_id, &fx.actor())
            .await
            .unwrap()
    );
    assert!(
        !fx.files
            .delete_document(item.id, msds_2026.file_id, &fx.actor())
            .await
            .unwrap()
    );
    let found = fx
        .files
        .find_document(item.id, msds_2025.file_id)
        .await
        .unwrap()
        .unwrap();
    assert!(found.is_current);
    let jobs = fx.delete_jobs("storage.delete_private").await;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0.as_slice(), std::slice::from_ref(&msds_2026.key));
    assert!((590..=600).contains(&jobs[0].1), "{}", jobs[0].1);
    assert_eq!(fx.deleted_files().await, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn document_vendor_rules_dates_and_patches(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let item = fx.item("GLY").await;
    let v = fx.vendor("V1").await;
    let off = fx.vendor("OFF").await;
    let deactivate = VendorPatch {
        is_active: Some(false),
        ..Default::default()
    };
    fx.vendors
        .update(off, deactivate.clone(), "TEST")
        .await
        .unwrap();

    let files_before: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        fx.add_document(item.id, DocType::Msds, Some(off), None)
            .await,
        DocumentWrite::VendorInactive
    );
    assert_eq!(
        fx.add_document(item.id, DocType::Msds, Some(Uuid::now_v7()), None)
            .await,
        DocumentWrite::VendorNotFound
    );
    assert_eq!(
        fx.add_document(Uuid::now_v7(), DocType::Msds, None, None)
            .await,
        DocumentWrite::ItemNotFound
    );
    let files_after: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        files_before, files_after,
        "bị từ chối thì không ghi `files`"
    );

    let doc = fx
        .document(item.id, DocType::Msds, Some(v), Some("2026-01-01"))
        .await;
    let patch = |p: ItemDocumentPatch| fx.files.update_document(item.id, doc.file_id, p, "TEST");

    // Sửa tiêu đề, xoá phiên bản, thêm hạn.
    let updated = patch(ItemDocumentPatch {
        title: Some("MSDS Glycerin".into()),
        version: Some(None),
        expires_on: Some(Some(date("2029-01-01"))),
        ..Default::default()
    })
    .await
    .unwrap();
    let DocumentWrite::Done(updated) = updated else {
        panic!("{updated:?}")
    };
    assert_eq!(
        (
            updated.title.as_str(),
            updated.version.as_deref(),
            updated.expires_on
        ),
        ("MSDS Glycerin", None, Some(date("2029-01-01")))
    );
    assert!(!updated.is_expired);

    // Hết hạn trước ngày ban hành → CHECK.
    let err = patch(ItemDocumentPatch {
        expires_on: Some(Some(date("2025-12-31"))),
        ..Default::default()
    })
    .await
    .unwrap_err();
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == CHK_ITEM_DOCUMENTS_EXPIRES_ON),
        "{err:?}"
    );

    // Đổi sang NCC đang tắt → từ chối; NCC hiện tại bị tắt thì sửa tài liệu vẫn được.
    assert_eq!(
        patch(ItemDocumentPatch {
            vendor_id: Some(Some(off)),
            ..Default::default()
        })
        .await
        .unwrap(),
        DocumentWrite::VendorInactive
    );
    fx.vendors.update(v, deactivate, "TEST").await.unwrap();
    let kept = patch(ItemDocumentPatch {
        vendor_id: Some(Some(v)),
        notes: Some(Some("NCC đã ngừng".into())),
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(
        matches!(&kept, DocumentWrite::Done(d) if d.vendor.as_ref().is_some_and(|x| !x.is_active))
    );
    // Bỏ NCC (tài liệu nội bộ), đổi loại.
    let internal = patch(ItemDocumentPatch {
        vendor_id: Some(None),
        doc_type: Some(DocType::Specification),
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(
        matches!(&internal, DocumentWrite::Done(d) if d.vendor.is_none() && d.doc_type == DocType::Specification)
    );

    // Hết hạn trong quá khứ → is_expired.
    let expired = patch(ItemDocumentPatch {
        issued_on: Some(None),
        expires_on: Some(Some(date("2020-01-01"))),
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(matches!(&expired, DocumentWrite::Done(d) if d.is_expired));

    // Không tìm thấy.
    let missing = fx
        .files
        .update_document(
            item.id,
            Uuid::now_v7(),
            ItemDocumentPatch::default(),
            "TEST",
        )
        .await
        .unwrap();
    assert_eq!(missing, DocumentWrite::DocumentNotFound);
    let missing = fx
        .files
        .update_document(
            Uuid::now_v7(),
            doc.file_id,
            ItemDocumentPatch::default(),
            "TEST",
        )
        .await
        .unwrap();
    assert_eq!(missing, DocumentWrite::ItemNotFound);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn deleting_item_retires_its_files_and_vendor_with_documents_is_kept(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let item = fx.item("GLY").await;
    let v = fx.vendor("V1").await;
    let a = fx.image(item.id).await;
    let b = fx.image(item.id).await;
    let doc = fx.document(item.id, DocType::Msds, Some(v), None).await;

    // NCC là nguồn của tài liệu → không xoá được (lịch sử phải giữ).
    assert_eq!(
        fx.vendors.delete(v, "TEST").await.unwrap(),
        VendorDeletion::HasDocuments(1)
    );

    // Bảng khác còn trỏ tới hàng hoá → rollback cả phần gỡ file.
    sqlx::query("CREATE TABLE t_ref (item_id UUID REFERENCES items (id))")
        .execute(&fx.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO t_ref VALUES ($1)")
        .bind(item.id)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        fx.items.delete(item.id, "TEST").await.unwrap(),
        ItemDeletion::Referenced
    );
    assert_eq!(fx.files.images(item.id).await.unwrap().unwrap().len(), 2);
    assert!(fx.delete_jobs("storage.delete_public").await.is_empty());
    assert_eq!(fx.deleted_files().await, 0);

    sqlx::query("DROP TABLE t_ref")
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        fx.items.delete(item.id, "TEST").await.unwrap(),
        ItemDeletion::Deleted
    );
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM item_images) + (SELECT count(*) FROM item_documents)",
    )
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    assert_eq!(fx.deleted_files().await, 3);
    let public = fx.delete_jobs("storage.delete_public").await;
    assert_eq!(public.len(), 1);
    let mut keys = public[0].0.clone();
    keys.sort();
    let mut expected: Vec<String> = [a, b]
        .iter()
        .flat_map(|f| {
            let dir = format!("items/{}/images/{f}", item.id);
            [format!("{dir}/main.jpg"), format!("{dir}/thumb.jpg")]
        })
        .collect();
    expected.sort();
    assert_eq!(keys, expected);
    let private = fx.delete_jobs("storage.delete_private").await;
    assert_eq!(private.len(), 1);
    assert_eq!(private[0].0.as_slice(), std::slice::from_ref(&doc.key));

    // Hàng không có file: không xếp job rỗng.
    let bare = fx.item("BARE").await;
    assert_eq!(
        fx.items.delete(bare.id, "TEST").await.unwrap(),
        ItemDeletion::Deleted
    );
    assert_eq!(fx.delete_jobs("storage.delete_public").await.len(), 1);
    assert_eq!(fx.delete_jobs("storage.delete_private").await.len(), 1);

    // Hết tài liệu → xoá được NCC.
    assert_eq!(
        fx.vendors.delete(v, "TEST").await.unwrap(),
        VendorDeletion::Deleted
    );
}
