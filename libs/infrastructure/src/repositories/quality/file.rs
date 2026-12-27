use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        purchase_order::UserRef,
        quality::{DocStatus, QualityDoc, QualityFile},
        stock::CoaFile,
    },
    repositories::{
        RepoError,
        quality::{QualityRefusal, Refusable, file::QualityFileRepo},
        stock::NewCoaFile,
    },
};
use sqlx::{
    AssertSqlSafe, PgConnection, PgPool,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{UserCol, accept, user_json};
use crate::{
    persistence::error::map_sqlx_error, postgres::tx::begin_as,
    repositories::stock::vendor_lot::INSERT_FILE,
};

#[derive(Clone)]
pub struct PgQualityFileRepo {
    pool: PgPool,
}

impl PgQualityFileRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

static SELECT_FILES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT q.id, q.notes, q.created_at, {}, f.id AS file_id, f.path AS file_key, \
         f.original_name, f.mime_type, f.size \
         FROM quality_files q JOIN files f ON f.id = q.file_id \
         WHERE q.document_type = $1 AND q.document_id = $2 AND ($3::UUID IS NULL OR q.id = $3) \
         ORDER BY q.created_at, q.id",
        user_json("q", "created_by")
    )
});

#[derive(sqlx::FromRow)]
struct FileRow {
    id: Uuid,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    created_by: UserCol,
    file_id: Uuid,
    file_key: String,
    original_name: String,
    mime_type: String,
    size: i64,
}

impl From<FileRow> for QualityFile {
    fn from(r: FileRow) -> Self {
        let uploaded_by: UserRef = r.created_by.0.into();
        Self {
            id: r.id,
            notes: r.notes,
            file: CoaFile {
                file_id: r.file_id,
                key: r.file_key,
                original_name: r.original_name,
                mime_type: r.mime_type,
                size: r.size,
                uploaded_by,
                uploaded_at: r.created_at,
            },
        }
    }
}

fn table(doc: QualityDoc) -> &'static str {
    match doc {
        QualityDoc::ItemSpec => "item_specs",
        QualityDoc::LotTestReport => "lot_test_reports",
        QualityDoc::BatchRecord => "batch_records",
        QualityDoc::Deviation => "deviations",
        QualityDoc::Complaint => "complaints",
        QualityDoc::Equipment => "equipment",
        QualityDoc::ControlledDocument => "controlled_documents",
        QualityDoc::InternalAudit => "internal_audits",
        QualityDoc::Training => "training_records",
    }
}

async fn exists(conn: &mut PgConnection, doc: QualityDoc, id: Uuid) -> Result<bool, RepoError> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {} WHERE id = $1)", table(doc));
    sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(id)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

async fn accepts(
    conn: &mut PgConnection,
    doc: QualityDoc,
    id: Uuid,
) -> Result<Refusable<()>, RepoError> {
    if doc != QualityDoc::ControlledDocument {
        let found = exists(conn, doc, id).await?;
        return Ok(if found {
            Ok(())
        } else {
            Err(QualityRefusal::NotFound)
        });
    }
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM controlled_documents WHERE id = $1 FOR SHARE")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    let Some(status) = status else {
        return Ok(Err(QualityRefusal::NotFound));
    };
    Ok(match DocStatus::from_str(&status)? {
        DocStatus::Draft => Ok(()),
        other => Err(QualityRefusal::WrongStatus(other.as_str())),
    })
}

async fn fetch(
    conn: &mut PgConnection,
    doc: QualityDoc,
    id: Uuid,
    file_id: Option<Uuid>,
) -> Result<Vec<QualityFile>, RepoError> {
    let rows: Vec<FileRow> = sqlx::query_as(SELECT_FILES.as_str())
        .bind(doc.as_str())
        .bind(id)
        .bind(file_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows.into_iter().map(Into::into).collect())
}

impl QualityFileRepo for PgQualityFileRepo {
    async fn list(&self, doc: QualityDoc, id: Uuid) -> Result<Option<Vec<QualityFile>>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        if !exists(&mut conn, doc, id).await? {
            return Ok(None);
        }
        fetch(&mut conn, doc, id, None).await.map(Some)
    }

    async fn attach(
        &self,
        doc: QualityDoc,
        id: Uuid,
        file: NewCoaFile,
        notes: Option<String>,
        user_id: Uuid,
    ) -> Result<Refusable<Vec<QualityFile>>, RepoError> {
        let mut tx = begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;
        accept!(accepts(&mut tx, doc, id).await?);
        sqlx::query(INSERT_FILE)
            .bind(file.file_id)
            .bind(&file.original_name)
            .bind(file.mime_type)
            .bind(&file.destination)
            .bind(&file.file_name)
            .bind(format!("{}/{}", file.destination, file.file_name))
            .bind(file.size)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(
            "INSERT INTO quality_files (document_type, document_id, file_id, notes, created_by) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(doc.as_str())
        .bind(id)
        .bind(file.file_id)
        .bind(notes.as_deref())
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let files = fetch(&mut tx, doc, id, None).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(Ok(files))
    }

    async fn find(
        &self,
        doc: QualityDoc,
        id: Uuid,
        file_id: Uuid,
    ) -> Result<Option<QualityFile>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        Ok(fetch(&mut conn, doc, id, Some(file_id)).await?.pop())
    }
}
