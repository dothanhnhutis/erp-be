use std::str::FromStr;

use domain::{
    entities::quality::{
        case::Case,
        document::{
            ControlledDocument, ControlledDocumentContent, ControlledDocumentFilter,
            ControlledDocuments, DocumentCategory,
        },
    },
    errors::DomainError,
    repositories::{
        RepoError,
        quality::{QualityRefusal, Refusable},
    },
};
use sqlx::{
    Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::case::{PgCase, Tx};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, push_contains_any},
};

#[derive(sqlx::FromRow)]
pub struct DocumentRow {
    code: String,
    version: i32,
    category: String,
    title: String,
    owner: Option<String>,
    change_summary: Option<String>,
    effective_on: Option<NaiveDate>,
    review_on: Option<NaiveDate>,
    training_required: bool,
    superseded_at: Option<DateTime<Utc>>,
    file_count: i64,
    training_count: i64,
}

impl PgCase for ControlledDocuments {
    const TABLE: &'static str = "controlled_documents";
    const PREFIX: &'static str = "TL";
    type Row = DocumentRow;

    fn columns() -> &'static str {
        "d.code, d.version, d.category, d.title, d.owner, d.change_summary, d.effective_on, \
         d.review_on, d.training_required, d.superseded_at, \
         (SELECT count(*) FROM quality_files q WHERE q.document_type = 'CONTROLLED_DOCUMENT' \
          AND q.document_id = d.id) AS file_count, \
         (SELECT count(*) FROM training_records t WHERE t.controlled_document_id = d.id \
          AND t.status = 'APPROVED') AS training_count"
    }

    fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &ControlledDocumentFilter) {
        let mut cond = Where::default();
        if let Some(q) = &f.q {
            push_contains_any(&mut cond, qb, &["d.code", "d.title", "d.doc_number"], q);
        }
        if let Some(status) = f.status {
            cond.next(qb).push("d.status = ").push_bind(status.as_str());
        }
        if let Some(category) = f.category {
            cond.next(qb)
                .push("d.category = ")
                .push_bind(category.as_str());
        }
        if let Some(current) = f.current {
            cond.next(qb)
                .push("(d.status = 'APPROVED' AND d.superseded_at IS NULL) = ")
                .push_bind(current);
        }
    }

    fn body(r: DocumentRow) -> Result<ControlledDocument, DomainError> {
        Ok(ControlledDocument {
            content: ControlledDocumentContent {
                code: r.code,
                category: DocumentCategory::from_str(&r.category)?,
                title: r.title,
                owner: r.owner,
                change_summary: r.change_summary,
                effective_on: r.effective_on,
                review_on: r.review_on,
                training_required: r.training_required,
            },
            version: r.version,
            superseded_at: r.superseded_at,
            file_count: r.file_count,
            training_count: r.training_count,
        })
    }

    async fn check(
        tx: &mut Tx<'_>,
        id: Option<Uuid>,
        c: &ControlledDocumentContent,
    ) -> Result<Refusable<()>, RepoError> {
        let open: Option<String> = sqlx::query_scalar(
            "SELECT doc_number FROM controlled_documents WHERE code = $1 \
             AND status IN ('DRAFT', 'SUBMITTED') AND id IS DISTINCT FROM $2",
        )
        .bind(&c.code)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        Ok(match open {
            Some(number) => Err(QualityRefusal::VersionOpen(number)),
            None => Ok(()),
        })
    }

    async fn insert(
        tx: &mut Tx<'_>,
        number: &str,
        c: &ControlledDocumentContent,
        user_id: Uuid,
    ) -> Result<Uuid, RepoError> {
        sqlx::query_scalar(
            "INSERT INTO controlled_documents (doc_number, created_by, code, category, title, \
             owner, change_summary, effective_on, review_on, training_required, version) \
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, COALESCE(max(version), 0) + 1 \
             FROM controlled_documents WHERE code = $3 RETURNING id",
        )
        .bind(number)
        .bind(user_id)
        .bind(&c.code)
        .bind(c.category.as_str())
        .bind(&c.title)
        .bind(c.owner.as_deref())
        .bind(c.change_summary.as_deref())
        .bind(c.effective_on)
        .bind(c.review_on)
        .bind(c.training_required)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)
    }

    async fn write(
        tx: &mut Tx<'_>,
        id: Uuid,
        c: &ControlledDocumentContent,
    ) -> Result<(), RepoError> {
        sqlx::query(
            "UPDATE controlled_documents d SET code = $2, category = $3, title = $4, owner = $5, \
             change_summary = $6, effective_on = $7, review_on = $8, training_required = $9, \
             version = CASE WHEN d.code = $2 THEN d.version ELSE \
             (SELECT COALESCE(max(x.version), 0) + 1 FROM controlled_documents x \
              WHERE x.code = $2) END, \
             revision = revision + 1 WHERE d.id = $1",
        )
        .bind(id)
        .bind(&c.code)
        .bind(c.category.as_str())
        .bind(&c.title)
        .bind(c.owner.as_deref())
        .bind(c.change_summary.as_deref())
        .bind(c.effective_on)
        .bind(c.review_on)
        .bind(c.training_required)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    async fn approved(
        tx: &mut Tx<'_>,
        case: &Case<ControlledDocument>,
        _user_id: Uuid,
    ) -> Result<(), RepoError> {
        sqlx::query(
            "UPDATE controlled_documents SET superseded_at = now() \
             WHERE code = $1 AND id <> $2 AND status = 'APPROVED' AND superseded_at IS NULL",
        )
        .bind(&case.body.content.code)
        .bind(case.header.id)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }
}
