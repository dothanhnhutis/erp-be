use domain::{
    entities::quality::internal_audit::{
        Finding, InternalAudit, InternalAuditFilter, InternalAudits,
    },
    errors::DomainError,
    repositories::{RepoError, quality::Refusable},
};
use sqlx::{
    Postgres, QueryBuilder,
    types::{Json, chrono::NaiveDate, uuid::Uuid},
};

use super::case::{PgCase, Tx};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, push_contains_any},
};

#[derive(sqlx::FromRow)]
pub struct InternalAuditRow {
    title: String,
    scope: String,
    planned_on: NaiveDate,
    held_on: Option<NaiveDate>,
    auditors: Option<String>,
    findings: Json<Vec<Finding>>,
    conclusion: Option<String>,
}

impl PgCase for InternalAudits {
    const TABLE: &'static str = "internal_audits";
    const PREFIX: &'static str = "TKT";
    type Row = InternalAuditRow;

    fn columns() -> &'static str {
        "d.title, d.scope, d.planned_on, d.held_on, d.auditors, d.findings, d.conclusion"
    }

    fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &InternalAuditFilter) {
        let mut cond = Where::default();
        if let Some(q) = &f.q {
            push_contains_any(
                &mut cond,
                qb,
                &["d.doc_number", "d.title", "d.scope", "d.auditors"],
                q,
            );
        }
        if let Some(status) = f.status {
            cond.next(qb).push("d.status = ").push_bind(status.as_str());
        }
    }

    fn body(r: InternalAuditRow) -> Result<InternalAudit, DomainError> {
        Ok(InternalAudit {
            title: r.title,
            scope: r.scope,
            planned_on: r.planned_on,
            held_on: r.held_on,
            auditors: r.auditors,
            findings: r.findings.0,
            conclusion: r.conclusion,
        })
    }

    async fn check(
        _tx: &mut Tx<'_>,
        _id: Option<Uuid>,
        _content: &InternalAudit,
    ) -> Result<Refusable<()>, RepoError> {
        Ok(Ok(()))
    }

    async fn insert(
        tx: &mut Tx<'_>,
        number: &str,
        a: &InternalAudit,
        user_id: Uuid,
    ) -> Result<Uuid, RepoError> {
        sqlx::query_scalar(
            "INSERT INTO internal_audits (doc_number, created_by, title, scope, planned_on, \
             held_on, auditors, findings, conclusion) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
        )
        .bind(number)
        .bind(user_id)
        .bind(&a.title)
        .bind(&a.scope)
        .bind(a.planned_on)
        .bind(a.held_on)
        .bind(a.auditors.as_deref())
        .bind(Json(&a.findings))
        .bind(a.conclusion.as_deref())
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)
    }

    async fn write(tx: &mut Tx<'_>, id: Uuid, a: &InternalAudit) -> Result<(), RepoError> {
        sqlx::query(
            "UPDATE internal_audits SET title = $2, scope = $3, planned_on = $4, held_on = $5, \
             auditors = $6, findings = $7, conclusion = $8, revision = revision + 1 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(&a.title)
        .bind(&a.scope)
        .bind(a.planned_on)
        .bind(a.held_on)
        .bind(a.auditors.as_deref())
        .bind(Json(&a.findings))
        .bind(a.conclusion.as_deref())
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }
}
