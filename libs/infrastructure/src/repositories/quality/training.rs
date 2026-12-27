use domain::{
    entities::quality::{
        document::DocumentRef,
        training::{Attendee, Training, TrainingContent, TrainingFilter, TrainingText, Trainings},
    },
    errors::DomainError,
    repositories::{
        RepoError,
        quality::{QualityRefusal, Refusable},
    },
};
use sqlx::{
    Postgres, QueryBuilder,
    types::{Json, chrono::NaiveDate, uuid::Uuid},
};

use super::case::{JsonCol, PgCase, Tx, known};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, push_contains_any},
};

#[derive(serde::Deserialize)]
struct DocumentRefJson {
    id: Uuid,
    code: String,
    version: i32,
    title: String,
}

#[derive(sqlx::FromRow)]
pub struct TrainingRow {
    title: String,
    held_on: NaiveDate,
    trainer: Option<String>,
    content: Option<String>,
    assessment: Option<String>,
    attendees: Json<Vec<Attendee>>,
    document: JsonCol<DocumentRefJson>,
}

impl PgCase for Trainings {
    const TABLE: &'static str = "training_records";
    const PREFIX: &'static str = "DT";
    type Row = TrainingRow;

    fn columns() -> &'static str {
        "d.title, d.held_on, d.trainer, d.content, d.assessment, d.attendees, \
         (SELECT jsonb_build_object('id', c.id, 'code', c.code, 'version', c.version, \
          'title', c.title) FROM controlled_documents c \
          WHERE c.id = d.controlled_document_id) AS document"
    }

    fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &TrainingFilter) {
        let mut cond = Where::default();
        if let Some(q) = &f.q {
            push_contains_any(
                &mut cond,
                qb,
                &["d.doc_number", "d.title", "d.trainer", "d.attendees::TEXT"],
                q,
            );
        }
        if let Some(status) = f.status {
            cond.next(qb).push("d.status = ").push_bind(status.as_str());
        }
        if let Some(id) = f.document_id {
            cond.next(qb)
                .push("d.controlled_document_id = ")
                .push_bind(id);
        }
    }

    fn body(r: TrainingRow) -> Result<Training, DomainError> {
        Ok(Training {
            text: TrainingText {
                title: r.title,
                held_on: r.held_on,
                trainer: r.trainer,
                content: r.content,
                assessment: r.assessment,
                attendees: r.attendees.0,
            },
            document: r.document.map(|d| DocumentRef {
                id: d.0.id,
                code: d.0.code,
                version: d.0.version,
                title: d.0.title,
            }),
        })
    }

    async fn check(
        tx: &mut Tx<'_>,
        _id: Option<Uuid>,
        c: &TrainingContent,
    ) -> Result<Refusable<()>, RepoError> {
        if let Some(id) = c.document_id
            && !known(tx, "controlled_documents", &[id]).await?
        {
            return Ok(Err(QualityRefusal::DocumentNotFound));
        }
        Ok(Ok(()))
    }

    async fn insert(
        tx: &mut Tx<'_>,
        number: &str,
        c: &TrainingContent,
        user_id: Uuid,
    ) -> Result<Uuid, RepoError> {
        let t = &c.text;
        sqlx::query_scalar(
            "INSERT INTO training_records (doc_number, created_by, title, held_on, trainer, \
             content, assessment, attendees, controlled_document_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
        )
        .bind(number)
        .bind(user_id)
        .bind(&t.title)
        .bind(t.held_on)
        .bind(t.trainer.as_deref())
        .bind(t.content.as_deref())
        .bind(t.assessment.as_deref())
        .bind(Json(&t.attendees))
        .bind(c.document_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)
    }

    async fn write(tx: &mut Tx<'_>, id: Uuid, c: &TrainingContent) -> Result<(), RepoError> {
        let t = &c.text;
        sqlx::query(
            "UPDATE training_records SET title = $2, held_on = $3, trainer = $4, content = $5, \
             assessment = $6, attendees = $7, controlled_document_id = $8, \
             revision = revision + 1 WHERE id = $1",
        )
        .bind(id)
        .bind(&t.title)
        .bind(t.held_on)
        .bind(t.trainer.as_deref())
        .bind(t.content.as_deref())
        .bind(t.assessment.as_deref())
        .bind(Json(&t.attendees))
        .bind(c.document_id)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }
}
