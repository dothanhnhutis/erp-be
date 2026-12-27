use std::str::FromStr;

use domain::{
    entities::{
        document_event::DocumentAction,
        quality::{DocStatus, QualityDoc},
    },
    repositories::{
        RepoError,
        quality::{QualityRefusal, Refusable},
    },
};
use sqlx::{AssertSqlSafe, PgConnection, Postgres, Transaction, types::uuid::Uuid};

use super::{accept, log, request_review};
use crate::persistence::error::map_sqlx_error;

pub(crate) struct Workflow {
    pub doc: QualityDoc,
    pub table: &'static str,
}

pub(crate) struct LockedDoc {
    pub status: DocStatus,
    pub revision: i32,
    pub created_by: Uuid,
    pub submitted_by: Option<Uuid>,
}

impl LockedDoc {
    pub fn is(self, status: DocStatus) -> Refusable<Self> {
        if self.status != status {
            return Err(QualityRefusal::WrongStatus(self.status.as_str()));
        }
        Ok(self)
    }

    pub fn at_revision(self, revision: i32) -> Refusable<Self> {
        if self.revision != revision {
            return Err(QualityRefusal::Stale);
        }
        Ok(self)
    }
}

impl Workflow {
    async fn lock(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
    ) -> Result<Refusable<LockedDoc>, RepoError> {
        let sql = format!(
            "SELECT status, revision, created_by, submitted_by FROM {} WHERE id = $1 FOR UPDATE",
            self.table
        );
        let row: Option<(String, i32, Uuid, Option<Uuid>)> = sqlx::query_as(AssertSqlSafe(sql))
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let Some((status, revision, created_by, submitted_by)) = row else {
            return Ok(Err(QualityRefusal::NotFound));
        };
        Ok(Ok(LockedDoc {
            status: DocStatus::from_str(&status)?,
            revision,
            created_by,
            submitted_by,
        }))
    }

    pub async fn lock_draft(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
    ) -> Result<Refusable<LockedDoc>, RepoError> {
        Ok(self
            .lock(conn, id)
            .await?
            .and_then(|d| d.is(DocStatus::Draft)))
    }

    pub async fn submit(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        user_id: Uuid,
    ) -> Result<(), RepoError> {
        let sql = format!(
            "UPDATE {} SET status = 'SUBMITTED', submitted_at = now(), submitted_by = $2, \
             review_notes = NULL WHERE id = $1",
            self.table
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(id)
            .bind(user_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
        request_review(tx, self.doc, id, user_id).await
    }

    pub async fn approve(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
    ) -> Result<Refusable<()>, RepoError> {
        let doc = accept!(
            self.lock(tx, id)
                .await?
                .and_then(|d| d.is(DocStatus::Submitted))
                .and_then(|d| d.at_revision(revision))
        );
        if user_id == doc.created_by || Some(user_id) == doc.submitted_by {
            return Ok(Err(QualityRefusal::SelfApproval));
        }
        let sql = format!(
            "UPDATE {} SET status = 'APPROVED', approved_at = now(), approved_by = $2 \
             WHERE id = $1",
            self.table
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(id)
            .bind(user_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
        log(tx, self.doc, id, DocumentAction::Approve, None, user_id).await?;
        Ok(Ok(()))
    }

    pub async fn reject(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        reason: &str,
        user_id: Uuid,
    ) -> Result<Refusable<()>, RepoError> {
        accept!(
            self.lock(tx, id)
                .await?
                .and_then(|d| d.is(DocStatus::Submitted))
        );
        let sql = format!(
            "UPDATE {} SET status = 'DRAFT', submitted_at = NULL, submitted_by = NULL, \
             review_notes = $2, revision = revision + 1 WHERE id = $1",
            self.table
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(id)
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
        log(
            tx,
            self.doc,
            id,
            DocumentAction::Reject,
            Some(reason),
            user_id,
        )
        .await?;
        Ok(Ok(()))
    }
}
