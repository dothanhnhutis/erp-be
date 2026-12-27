use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::quality::{
        case::Severity,
        complaint::{Complaint, ComplaintContent, ComplaintFilter, ComplaintText, Complaints},
    },
    errors::DomainError,
    repositories::{
        RepoError,
        quality::{QualityRefusal, Refusable},
    },
};
use sqlx::{
    Postgres, QueryBuilder,
    types::{chrono::NaiveDate, uuid::Uuid},
};

use super::case::{CodeRefJson, JsonCol, LOT_JSON, LotJson, PgCase, Tx, code_ref_json, known};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, push_contains_any},
};

static COLUMNS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "d.severity, d.title, d.received_on, d.contact, d.qty_text, d.description, \
         d.investigation, d.justified, d.root_cause, d.corrective_action, d.recall_needed, \
         d.reply, d.replied_on, {}, {}, \
         (SELECT {LOT_JSON} FROM lots l WHERE l.id = d.lot_id) AS lot",
        code_ref_json("customers", "customer_id", "customer"),
        code_ref_json("items", "item_id", "item"),
    )
});

#[derive(sqlx::FromRow)]
pub struct ComplaintRow {
    severity: String,
    title: String,
    received_on: NaiveDate,
    contact: Option<String>,
    qty_text: Option<String>,
    description: String,
    investigation: Option<String>,
    justified: Option<bool>,
    root_cause: Option<String>,
    corrective_action: Option<String>,
    recall_needed: Option<bool>,
    reply: Option<String>,
    replied_on: Option<NaiveDate>,
    customer: JsonCol<CodeRefJson>,
    item: JsonCol<CodeRefJson>,
    lot: JsonCol<LotJson>,
}

impl PgCase for Complaints {
    const TABLE: &'static str = "complaints";
    const PREFIX: &'static str = "KN";
    type Row = ComplaintRow;

    fn columns() -> &'static str {
        &COLUMNS
    }

    fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &ComplaintFilter) {
        let mut cond = Where::default();
        if let Some(q) = &f.q {
            push_contains_any(&mut cond, qb, &["d.doc_number", "d.title", "d.contact"], q);
        }
        if let Some(status) = f.status {
            cond.next(qb).push("d.status = ").push_bind(status.as_str());
        }
        if let Some(severity) = f.severity {
            cond.next(qb)
                .push("d.severity = ")
                .push_bind(severity.as_str());
        }
        for (column, id) in [
            ("d.customer_id = ", f.customer_id),
            ("d.item_id = ", f.item_id),
            ("d.lot_id = ", f.lot_id),
        ] {
            if let Some(id) = id {
                cond.next(qb).push(column).push_bind(id);
            }
        }
    }

    fn body(r: ComplaintRow) -> Result<Complaint, DomainError> {
        Ok(Complaint {
            text: ComplaintText {
                severity: Severity::from_str(&r.severity)?,
                title: r.title,
                received_on: r.received_on,
                contact: r.contact,
                qty_text: r.qty_text,
                description: r.description,
                investigation: r.investigation,
                justified: r.justified,
                root_cause: r.root_cause,
                corrective_action: r.corrective_action,
                recall_needed: r.recall_needed,
                reply: r.reply,
                replied_on: r.replied_on,
            },
            customer: r.customer.map(|c| c.0.into()),
            item: r.item.map(|i| i.0.into()),
            lot: r.lot.map(|l| l.0.try_into()).transpose()?,
        })
    }

    async fn check(
        tx: &mut Tx<'_>,
        _id: Option<Uuid>,
        c: &ComplaintContent,
    ) -> Result<Refusable<()>, RepoError> {
        for (table, id, refusal) in [
            ("customers", c.customer_id, QualityRefusal::CustomerNotFound),
            ("items", c.item_id, QualityRefusal::ItemNotFound),
            ("lots", c.lot_id, QualityRefusal::LotNotFound),
        ] {
            if let Some(id) = id
                && !known(tx, table, &[id]).await?
            {
                return Ok(Err(refusal));
            }
        }
        Ok(Ok(()))
    }

    async fn insert(
        tx: &mut Tx<'_>,
        number: &str,
        c: &ComplaintContent,
        user_id: Uuid,
    ) -> Result<Uuid, RepoError> {
        let t = &c.text;
        sqlx::query_scalar(
            "INSERT INTO complaints (doc_number, created_by, severity, title, received_on, \
             customer_id, contact, item_id, lot_id, qty_text, description, investigation, \
             justified, root_cause, corrective_action, recall_needed, reply, replied_on) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, \
             COALESCE((SELECT item_id FROM lots WHERE id = $9), $8), $9, $10, $11, $12, $13, \
             $14, $15, $16, $17, $18) RETURNING id",
        )
        .bind(number)
        .bind(user_id)
        .bind(t.severity.as_str())
        .bind(&t.title)
        .bind(t.received_on)
        .bind(c.customer_id)
        .bind(t.contact.as_deref())
        .bind(c.item_id)
        .bind(c.lot_id)
        .bind(t.qty_text.as_deref())
        .bind(&t.description)
        .bind(t.investigation.as_deref())
        .bind(t.justified)
        .bind(t.root_cause.as_deref())
        .bind(t.corrective_action.as_deref())
        .bind(t.recall_needed)
        .bind(t.reply.as_deref())
        .bind(t.replied_on)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)
    }

    async fn write(tx: &mut Tx<'_>, id: Uuid, c: &ComplaintContent) -> Result<(), RepoError> {
        let t = &c.text;
        sqlx::query(
            "UPDATE complaints SET severity = $2, title = $3, received_on = $4, \
             customer_id = $5, contact = $6, \
             item_id = COALESCE((SELECT item_id FROM lots WHERE id = $8), $7), lot_id = $8, \
             qty_text = $9, description = $10, investigation = $11, justified = $12, \
             root_cause = $13, corrective_action = $14, recall_needed = $15, reply = $16, \
             replied_on = $17, revision = revision + 1 WHERE id = $1",
        )
        .bind(id)
        .bind(t.severity.as_str())
        .bind(&t.title)
        .bind(t.received_on)
        .bind(c.customer_id)
        .bind(t.contact.as_deref())
        .bind(c.item_id)
        .bind(c.lot_id)
        .bind(t.qty_text.as_deref())
        .bind(&t.description)
        .bind(t.investigation.as_deref())
        .bind(t.justified)
        .bind(t.root_cause.as_deref())
        .bind(t.corrective_action.as_deref())
        .bind(t.recall_needed)
        .bind(t.reply.as_deref())
        .bind(t.replied_on)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }
}
