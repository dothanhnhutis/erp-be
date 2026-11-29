//! Ảnh (`item_images`, bucket public) + tài liệu (`item_documents`, bucket private) của hàng
//! hoá. Metadata chung ở `files`. Alias: `ii` = item_images, `d` = item_documents, `f` = files,
//! `u` = users (người upload), `v` = vendors.
//!
//! Ghi: khoá dòng `items` `FOR NO KEY UPDATE` trước (các thao tác file trên cùng hàng hoá chạy
//! tuần tự, xoá hàng hoá `FOR UPDATE` phải chờ) nhưng không chặn khoá ngoại từ bảng khác.

use std::str::FromStr;

use domain::{
    entities::{
        item_file::{
            DocType, ITEM_IMAGE_MAIN_FILE, ITEM_IMAGE_THUMB_FILE, ItemDocumentRecord,
            ItemImageRecord, ItemImageRef,
        },
        purchase_order::UserRef,
        vendor::VendorRef,
    },
    errors::DomainError,
    outbox::{
        DeletePrivateObjectsJob, DeletePublicObjectsJob, OutboxMessage, STORAGE_DELETE_PRIVATE,
        STORAGE_DELETE_PUBLIC,
    },
    repositories::{
        RepoError,
        item_file::{
            DOCUMENT_DELETE_DELAY_SECS, DocumentWrite, IMAGE_DELETE_DELAY_SECS, ImageWrite,
            ItemDocumentFilter, ItemDocumentPatch, ItemFileRepo, MAX_IMAGES_PER_ITEM,
            NewItemDocument, NewItemImage,
        },
    },
};
use serde::Serialize;
use sqlx::{
    Executor, PgPool, Postgres, Transaction,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use crate::{outbox, persistence::error::map_sqlx_error, postgres::tx::begin_as};

#[derive(Clone)]
pub struct PgItemFileRepo {
    pool: PgPool,
}

impl PgItemFileRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

macro_rules! select_images {
    ($where:literal) => {
        concat!(
            "SELECT ii.file_id, ii.item_id, ii.width, ii.height, ii.is_primary, ii.created_at, \
             f.destination, f.size, f.original_name, \
             u.id AS user_id, u.username, u.email \
             FROM item_images ii \
             JOIN files f ON f.id = ii.file_id \
             JOIN users u ON u.id = f.uploaded_by \
             WHERE ",
            $where,
            " ORDER BY ii.is_primary DESC, ii.created_at, ii.file_id"
        )
    };
}

/// Ảnh của hàng hoá `$1`: ảnh chính trước, rồi theo thời điểm upload.
pub(crate) const SELECT_IMAGES: &str = select_images!("ii.item_id = $1");
const SELECT_IMAGE: &str = select_images!("ii.item_id = $1 AND ii.file_id = $2");

/// Tài liệu của hàng hoá `$1` (`$2` NULL = mọi tài liệu). `rn` tính trên MỌI tài liệu của hàng
/// hoá rồi mới lọc theo `$2`: `rn = 1` = mới nhất của nhóm (loại, NCC) theo ngày ban hành (thiếu
/// thì ngày upload, giờ Việt Nam) rồi thời điểm upload.
const SELECT_DOCUMENTS: &str = r#"
    SELECT * FROM (
        SELECT d.file_id, d.item_id, d.doc_type, d.title, d.version, d.issued_on, d.expires_on,
               d.notes, d.created_at, d.updated_at,
               f.path, f.original_name, f.mime_type, f.size,
               u.id AS user_id, u.username, u.email,
               v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name,
               v.is_active AS vendor_is_active,
               row_number() OVER (
                   PARTITION BY d.doc_type, d.vendor_id
                   ORDER BY COALESCE(d.issued_on, (d.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE) DESC,
                            d.created_at DESC, d.file_id DESC
               ) AS rn,
               COALESCE(d.expires_on < (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE, FALSE)
                   AS is_expired
        FROM item_documents d
        JOIN files f ON f.id = d.file_id
        JOIN users u ON u.id = f.uploaded_by
        LEFT JOIN vendors v ON v.id = d.vendor_id
        WHERE d.item_id = $1
    ) x
    WHERE $2::UUID IS NULL OR x.file_id = $2
    ORDER BY array_position(
                 ARRAY['MSDS', 'TDS', 'COMPOSITION', 'SPECIFICATION', 'CERTIFICATE', 'OTHER']::VARCHAR[],
                 x.doc_type),
             x.vendor_code NULLS FIRST, x.rn, x.created_at DESC
"#;

const LOCK_ITEM: &str = "SELECT 1 FROM items WHERE id = $1 FOR NO KEY UPDATE";

const INSERT_FILE: &str = r#"
    INSERT INTO files
        (id, original_name, mime_type, destination, file_name, path, size, uploaded_by, visibility)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
"#;

/// `$5`..`$14`: từng cặp (có đổi không, giá trị mới — NULL = xoá) cho trường xoá được.
const UPDATE_DOCUMENT: &str = r#"
    UPDATE item_documents
    SET doc_type = COALESCE($3::VARCHAR, doc_type),
        title = COALESCE($4::VARCHAR, title),
        vendor_id = CASE WHEN $5::BOOLEAN THEN $6::UUID ELSE vendor_id END,
        version = CASE WHEN $7::BOOLEAN THEN $8::VARCHAR ELSE version END,
        issued_on = CASE WHEN $9::BOOLEAN THEN $10::DATE ELSE issued_on END,
        expires_on = CASE WHEN $11::BOOLEAN THEN $12::DATE ELSE expires_on END,
        notes = CASE WHEN $13::BOOLEAN THEN $14::VARCHAR ELSE notes END
    WHERE item_id = $1 AND file_id = $2
"#;

#[derive(sqlx::FromRow)]
struct ImageRow {
    file_id: Uuid,
    item_id: Uuid,
    width: i32,
    height: i32,
    is_primary: bool,
    created_at: DateTime<Utc>,
    destination: String,
    size: i64,
    original_name: String,
    user_id: Uuid,
    username: Option<String>,
    email: String,
}

impl From<ImageRow> for ItemImageRecord {
    fn from(r: ImageRow) -> Self {
        ItemImageRecord {
            image: ItemImageRef {
                file_id: r.file_id,
                destination: r.destination,
            },
            item_id: r.item_id,
            width: r.width,
            height: r.height,
            is_primary: r.is_primary,
            size: r.size,
            original_name: r.original_name,
            uploaded_by: UserRef {
                id: r.user_id,
                username: r.username,
                email: r.email,
            },
            created_at: r.created_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct DocumentRow {
    file_id: Uuid,
    item_id: Uuid,
    doc_type: String,
    title: String,
    version: Option<String>,
    issued_on: Option<NaiveDate>,
    expires_on: Option<NaiveDate>,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    path: String,
    original_name: String,
    mime_type: String,
    size: i64,
    user_id: Uuid,
    username: Option<String>,
    email: String,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    rn: i64,
    is_expired: bool,
}

impl TryFrom<DocumentRow> for ItemDocumentRecord {
    type Error = DomainError;
    fn try_from(r: DocumentRow) -> Result<Self, Self::Error> {
        let doc_type = DocType::from_str(&r.doc_type)?;
        let vendor = match (
            r.vendor_id,
            r.vendor_code,
            r.vendor_name,
            r.vendor_is_active,
        ) {
            (Some(id), Some(code), Some(name), Some(is_active)) => Some(VendorRef {
                id,
                code,
                name,
                is_active,
            }),
            _ => None,
        };
        Ok(ItemDocumentRecord {
            file_id: r.file_id,
            item_id: r.item_id,
            doc_type,
            vendor,
            title: r.title,
            version: r.version,
            issued_on: r.issued_on,
            expires_on: r.expires_on,
            notes: r.notes,
            key: r.path,
            original_name: r.original_name,
            mime_type: r.mime_type,
            size: r.size,
            uploaded_by: UserRef {
                id: r.user_id,
                username: r.username,
                email: r.email,
            },
            is_current: !doc_type.is_versioned() || r.rn == 1,
            is_expired: r.is_expired,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

/// `true` nếu hàng hoá tồn tại (và đã khoá).
async fn lock_item(tx: &mut Transaction<'_, Postgres>, item_id: Uuid) -> Result<bool, RepoError> {
    let found: Option<i32> = sqlx::query_scalar(LOCK_ITEM)
        .bind(item_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    Ok(found.is_some())
}

async fn item_exists<'e, E>(executor: E, item_id: Uuid) -> Result<bool, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM items WHERE id = $1)")
        .bind(item_id)
        .fetch_one(executor)
        .await
        .map_err(map_sqlx_error)
}

pub(crate) async fn fetch_images<'e, E>(
    executor: E,
    item_id: Uuid,
) -> Result<Vec<ItemImageRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let rows: Vec<ImageRow> = sqlx::query_as(SELECT_IMAGES)
        .bind(item_id)
        .fetch_all(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows.into_iter().map(Into::into).collect())
}

async fn fetch_image<'e, E>(
    executor: E,
    item_id: Uuid,
    file_id: Uuid,
) -> Result<Option<ItemImageRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let row: Option<ImageRow> = sqlx::query_as(SELECT_IMAGE)
        .bind(item_id)
        .bind(file_id)
        .fetch_optional(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(row.map(Into::into))
}

/// `file_id` NULL = mọi tài liệu của hàng hoá.
async fn fetch_documents<'e, E>(
    executor: E,
    item_id: Uuid,
    file_id: Option<Uuid>,
) -> Result<Vec<ItemDocumentRecord>, RepoError>
where
    E: Executor<'e, Database = Postgres>,
{
    let rows: Vec<DocumentRow> = sqlx::query_as(SELECT_DOCUMENTS)
        .bind(item_id)
        .bind(file_id)
        .fetch_all(executor)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(ItemDocumentRecord::try_from)
        .collect::<Result<_, _>>()?)
}

async fn fetch_document(
    tx: &mut Transaction<'_, Postgres>,
    item_id: Uuid,
    file_id: Uuid,
) -> Result<Option<ItemDocumentRecord>, RepoError> {
    Ok(fetch_documents(&mut **tx, item_id, Some(file_id))
        .await?
        .into_iter()
        .next())
}

/// `None` = không có, `Some(false)` = đang tắt. Khoá `FOR SHARE`: không bị tắt / xoá xen giữa.
async fn vendor_active(
    tx: &mut Transaction<'_, Postgres>,
    vendor_id: Uuid,
) -> Result<Option<bool>, RepoError> {
    sqlx::query_scalar("SELECT is_active FROM vendors WHERE id = $1 FOR SHARE")
        .bind(vendor_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)
}

/// Xếp job xoá object sau `delay_secs` (bỏ qua nếu không có key).
async fn queue_delete<J: Serialize>(
    tx: &mut Transaction<'_, Postgres>,
    topic: &'static str,
    job: &J,
    delay_secs: u32,
) -> Result<(), RepoError> {
    let message = OutboxMessage {
        topic,
        payload: serde_json::to_string(job).map_err(|e| RepoError::Unexpected(Box::new(e)))?,
    };
    outbox::insert_at(tx, &message, delay_secs)
        .await
        .map_err(map_sqlx_error)
}

/// Xoá mềm các dòng `files` của ảnh vừa gỡ và xếp job xoá object (ảnh chính + ảnh nhỏ).
async fn retire_image_files(
    tx: &mut Transaction<'_, Postgres>,
    file_ids: &[Uuid],
) -> Result<(), RepoError> {
    if file_ids.is_empty() {
        return Ok(());
    }
    let destinations: Vec<String> = sqlx::query_scalar(
        "UPDATE files SET deleted_at = NOW() WHERE id = ANY($1) RETURNING destination",
    )
    .bind(file_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    let job = DeletePublicObjectsJob {
        keys: destinations
            .iter()
            .flat_map(|d| {
                [
                    format!("{d}/{ITEM_IMAGE_MAIN_FILE}"),
                    format!("{d}/{ITEM_IMAGE_THUMB_FILE}"),
                ]
            })
            .collect(),
    };
    queue_delete(tx, STORAGE_DELETE_PUBLIC, &job, IMAGE_DELETE_DELAY_SECS).await
}

/// Xoá mềm các dòng `files` của tài liệu vừa gỡ và xếp job xoá object khỏi bucket private
/// sau [`DOCUMENT_DELETE_DELAY_SECS`] (dùng chung cho mọi file private: COA, hoá đơn...).
pub(crate) async fn retire_document_files(
    tx: &mut Transaction<'_, Postgres>,
    file_ids: &[Uuid],
) -> Result<(), RepoError> {
    if file_ids.is_empty() {
        return Ok(());
    }
    let keys: Vec<String> =
        sqlx::query_scalar("UPDATE files SET deleted_at = NOW() WHERE id = ANY($1) RETURNING path")
            .bind(file_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
    queue_delete(
        tx,
        STORAGE_DELETE_PRIVATE,
        &DeletePrivateObjectsJob { keys },
        DOCUMENT_DELETE_DELAY_SECS,
    )
    .await
}

/// Gỡ mọi ảnh + tài liệu của hàng hoá (xoá hàng hoá), trong transaction của tầng gọi.
pub(crate) async fn retire_item_files(
    tx: &mut Transaction<'_, Postgres>,
    item_id: Uuid,
) -> Result<(), RepoError> {
    let images: Vec<Uuid> =
        sqlx::query_scalar("DELETE FROM item_images WHERE item_id = $1 RETURNING file_id")
            .bind(item_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
    retire_image_files(tx, &images).await?;
    let documents: Vec<Uuid> =
        sqlx::query_scalar("DELETE FROM item_documents WHERE item_id = $1 RETURNING file_id")
            .bind(item_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
    retire_document_files(tx, &documents).await
}

/// Trường có thể xoá: (có đổi không, giá trị mới).
fn change<T>(value: Option<Option<T>>) -> (bool, Option<T>) {
    match value {
        Some(v) => (true, v),
        None => (false, None),
    }
}

impl ItemFileRepo for PgItemFileRepo {
    async fn images(&self, item_id: Uuid) -> Result<Option<Vec<ItemImageRecord>>, RepoError> {
        let images = fetch_images(&self.pool, item_id).await?;
        if images.is_empty() && !item_exists(&self.pool, item_id).await? {
            return Ok(None);
        }
        Ok(Some(images))
    }

    async fn add_image(
        &self,
        item_id: Uuid,
        image: NewItemImage,
        uploader: Uuid,
    ) -> Result<ImageWrite, RepoError> {
        // Trả về trước commit → `tx` bị drop → rollback.
        let mut tx = begin_as(&self.pool, &uploader.to_string())
            .await
            .map_err(map_sqlx_error)?;
        if !lock_item(&mut tx, item_id).await? {
            return Ok(ImageWrite::ItemNotFound);
        }
        let (count, has_primary): (i64, bool) = sqlx::query_as(
            "SELECT count(*), COALESCE(bool_or(is_primary), FALSE) \
             FROM item_images WHERE item_id = $1",
        )
        .bind(item_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if count >= MAX_IMAGES_PER_ITEM {
            return Ok(ImageWrite::TooMany);
        }

        sqlx::query(INSERT_FILE)
            .bind(image.file_id)
            .bind(&image.original_name)
            .bind(image.mime_type)
            .bind(&image.destination)
            .bind(ITEM_IMAGE_MAIN_FILE)
            .bind(format!("{}/{ITEM_IMAGE_MAIN_FILE}", image.destination))
            .bind(image.size)
            .bind(uploader)
            .bind("PUBLIC")
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(
            "INSERT INTO item_images (file_id, item_id, width, height, is_primary) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(image.file_id)
        .bind(item_id)
        .bind(image.width)
        .bind(image.height)
        .bind(!has_primary)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_image(&mut *tx, item_id, image.file_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ImageWrite::Done(record))
    }

    async fn set_primary_image(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> Result<Option<ItemImageRecord>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if !lock_item(&mut tx, item_id).await? {
            return Ok(None);
        }
        let current: Option<bool> = sqlx::query_scalar(
            "SELECT is_primary FROM item_images WHERE item_id = $1 AND file_id = $2",
        )
        .bind(item_id)
        .bind(file_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        match current {
            None => return Ok(None),
            Some(true) => {}
            Some(false) => {
                // Hai câu: unique index kiểm tra từng dòng ngay lúc ghi → bỏ ảnh chính cũ trước.
                for sql in [
                    "UPDATE item_images SET is_primary = FALSE WHERE item_id = $1 AND is_primary",
                    "UPDATE item_images SET is_primary = TRUE WHERE item_id = $1 AND file_id = $2",
                ] {
                    sqlx::query(sql)
                        .bind(item_id)
                        .bind(file_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(map_sqlx_error)?;
                }
            }
        }
        let record = fetch_image(&mut *tx, item_id, file_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(record)
    }

    async fn delete_image(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> Result<bool, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if !lock_item(&mut tx, item_id).await? {
            return Ok(false);
        }
        let was_primary: Option<bool> = sqlx::query_scalar(
            "DELETE FROM item_images WHERE item_id = $1 AND file_id = $2 RETURNING is_primary",
        )
        .bind(item_id)
        .bind(file_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some(was_primary) = was_primary else {
            return Ok(false);
        };
        if was_primary {
            sqlx::query(
                "UPDATE item_images SET is_primary = TRUE WHERE file_id = ( \
                     SELECT file_id FROM item_images WHERE item_id = $1 \
                     ORDER BY created_at, file_id LIMIT 1)",
            )
            .bind(item_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        }
        retire_image_files(&mut tx, &[file_id]).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(true)
    }

    async fn documents(
        &self,
        item_id: Uuid,
        filter: &ItemDocumentFilter,
    ) -> Result<Option<Vec<ItemDocumentRecord>>, RepoError> {
        let documents = fetch_documents(&self.pool, item_id, None).await?;
        if documents.is_empty() && !item_exists(&self.pool, item_id).await? {
            return Ok(None);
        }
        // Lọc sau khi tính bản hiện hành (cần mọi tài liệu của hàng hoá); mỗi hàng chỉ vài chục.
        Ok(Some(
            documents
                .into_iter()
                .filter(|d| filter.doc_type.is_none_or(|t| d.doc_type == t))
                .filter(|d| {
                    filter
                        .vendor_id
                        .is_none_or(|v| d.vendor.as_ref().is_some_and(|x| x.id == v))
                })
                .filter(|d| !filter.current_only || d.is_current)
                .collect(),
        ))
    }

    async fn find_document(
        &self,
        item_id: Uuid,
        file_id: Uuid,
    ) -> Result<Option<ItemDocumentRecord>, RepoError> {
        Ok(fetch_documents(&self.pool, item_id, Some(file_id))
            .await?
            .into_iter()
            .next())
    }

    async fn add_document(
        &self,
        item_id: Uuid,
        document: NewItemDocument,
        uploader: Uuid,
    ) -> Result<DocumentWrite, RepoError> {
        let mut tx = begin_as(&self.pool, &uploader.to_string())
            .await
            .map_err(map_sqlx_error)?;
        if !lock_item(&mut tx, item_id).await? {
            return Ok(DocumentWrite::ItemNotFound);
        }
        if let Some(vendor_id) = document.vendor_id {
            match vendor_active(&mut tx, vendor_id).await? {
                None => return Ok(DocumentWrite::VendorNotFound),
                Some(false) => return Ok(DocumentWrite::VendorInactive),
                Some(true) => {}
            }
        }

        sqlx::query(INSERT_FILE)
            .bind(document.file_id)
            .bind(&document.original_name)
            .bind(document.mime_type)
            .bind(&document.destination)
            .bind(&document.file_name)
            .bind(format!("{}/{}", document.destination, document.file_name))
            .bind(document.size)
            .bind(uploader)
            .bind("PRIVATE")
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(
            "INSERT INTO item_documents \
                 (file_id, item_id, doc_type, vendor_id, title, version, issued_on, expires_on, notes) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(document.file_id)
        .bind(item_id)
        .bind(document.doc_type.as_str())
        .bind(document.vendor_id)
        .bind(&document.title)
        .bind(&document.version)
        .bind(document.issued_on)
        .bind(document.expires_on)
        .bind(&document.notes)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let record = fetch_document(&mut tx, item_id, document.file_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(DocumentWrite::Done(Box::new(record)))
    }

    async fn update_document(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        patch: ItemDocumentPatch,
        actor: &str,
    ) -> Result<DocumentWrite, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if !lock_item(&mut tx, item_id).await? {
            return Ok(DocumentWrite::ItemNotFound);
        }
        let current: Option<Option<Uuid>> = sqlx::query_scalar(
            "SELECT vendor_id FROM item_documents WHERE item_id = $1 AND file_id = $2 FOR UPDATE",
        )
        .bind(item_id)
        .bind(file_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some(current_vendor) = current else {
            return Ok(DocumentWrite::DocumentNotFound);
        };
        // Chỉ kiểm tra khi đổi sang NCC khác: sửa tên tài liệu của NCC đã tắt vẫn được.
        if let Some(Some(vendor_id)) = patch.vendor_id
            && current_vendor != Some(vendor_id)
        {
            match vendor_active(&mut tx, vendor_id).await? {
                None => return Ok(DocumentWrite::VendorNotFound),
                Some(false) => return Ok(DocumentWrite::VendorInactive),
                Some(true) => {}
            }
        }

        let (set_vendor, vendor) = change(patch.vendor_id);
        let (set_version, version) = change(patch.version);
        let (set_issued, issued_on) = change(patch.issued_on);
        let (set_expires, expires_on) = change(patch.expires_on);
        let (set_notes, notes) = change(patch.notes);
        sqlx::query(UPDATE_DOCUMENT)
            .bind(item_id)
            .bind(file_id)
            .bind(patch.doc_type.map(DocType::as_str))
            .bind(patch.title)
            .bind(set_vendor)
            .bind(vendor)
            .bind(set_version)
            .bind(version)
            .bind(set_issued)
            .bind(issued_on)
            .bind(set_expires)
            .bind(expires_on)
            .bind(set_notes)
            .bind(notes)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let record = fetch_document(&mut tx, item_id, file_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(DocumentWrite::Done(Box::new(record)))
    }

    async fn delete_document(
        &self,
        item_id: Uuid,
        file_id: Uuid,
        actor: &str,
    ) -> Result<bool, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if !lock_item(&mut tx, item_id).await? {
            return Ok(false);
        }
        let deleted = sqlx::query("DELETE FROM item_documents WHERE item_id = $1 AND file_id = $2")
            .bind(item_id)
            .bind(file_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
        if deleted == 0 {
            return Ok(false);
        }
        retire_document_files(&mut tx, &[file_id]).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(true)
    }
}
