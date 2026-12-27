use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::quality::{
        case::{Case, Severity},
        deviation::{
            Deviation, DeviationArea, DeviationContent, DeviationFilter, DeviationOrder,
            DeviationText, Deviations, Disposition,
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
    types::{chrono::NaiveDate, uuid::Uuid},
};

use super::{
    case::{JsonCol, LOT_JSON, LotJson, PgCase, Tx, known},
    reject_lot,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, push_contains_any},
};

static COLUMNS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "d.area, d.severity, d.title, d.occurred_on, d.description, d.containment, d.impact, \
         d.root_cause, d.corrective_action, d.preventive_action, d.disposition, \
         (SELECT jsonb_build_object('id', o.id, 'order_number', o.order_number, \
          'batch_no', o.batch_no) FROM production_orders o WHERE o.id = d.order_id) AS order_ref, \
         (SELECT jsonb_agg({LOT_JSON} ORDER BY l.lot_code) FROM deviation_lots dl \
          JOIN lots l ON l.id = dl.lot_id WHERE dl.deviation_id = d.id) AS lots"
    )
});

#[derive(serde::Deserialize)]
struct OrderJson {
    id: Uuid,
    order_number: String,
    batch_no: String,
}

#[derive(sqlx::FromRow)]
pub struct DeviationRow {
    area: String,
    severity: String,
    title: String,
    occurred_on: NaiveDate,
    description: String,
    containment: Option<String>,
    impact: Option<String>,
    root_cause: Option<String>,
    corrective_action: Option<String>,
    preventive_action: Option<String>,
    disposition: Option<String>,
    order_ref: JsonCol<OrderJson>,
    lots: JsonCol<Vec<LotJson>>,
}

async fn write_lots(tx: &mut Tx<'_>, id: Uuid, lot_ids: &[Uuid]) -> Result<(), RepoError> {
    sqlx::query("DELETE FROM deviation_lots WHERE deviation_id = $1 AND lot_id <> ALL($2)")
        .bind(id)
        .bind(lot_ids)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query(
        "INSERT INTO deviation_lots (deviation_id, lot_id) SELECT $1, unnest($2::UUID[]) \
         ON CONFLICT (deviation_id, lot_id) DO NOTHING",
    )
    .bind(id)
    .bind(lot_ids)
    .execute(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

impl PgCase for Deviations {
    const TABLE: &'static str = "deviations";
    const PREFIX: &'static str = "SL";
    type Row = DeviationRow;

    fn columns() -> &'static str {
        &COLUMNS
    }

    fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &DeviationFilter) {
        let mut cond = Where::default();
        if let Some(q) = &f.q {
            push_contains_any(&mut cond, qb, &["d.doc_number", "d.title"], q);
        }
        if let Some(status) = f.status {
            cond.next(qb).push("d.status = ").push_bind(status.as_str());
        }
        if let Some(severity) = f.severity {
            cond.next(qb)
                .push("d.severity = ")
                .push_bind(severity.as_str());
        }
        if let Some(order_id) = f.order_id {
            cond.next(qb).push("d.order_id = ").push_bind(order_id);
        }
        if let Some(lot_id) = f.lot_id {
            cond.next(qb)
                .push(
                    "(EXISTS (SELECT 1 FROM deviation_lots dl WHERE dl.deviation_id = d.id \
                     AND dl.lot_id = ",
                )
                .push_bind(lot_id)
                .push(") OR d.order_id = (SELECT production_order_id FROM lots WHERE id = ")
                .push_bind(lot_id)
                .push("))");
        }
    }

    fn body(r: DeviationRow) -> Result<Deviation, DomainError> {
        Ok(Deviation {
            text: DeviationText {
                area: DeviationArea::from_str(&r.area)?,
                severity: Severity::from_str(&r.severity)?,
                title: r.title,
                occurred_on: r.occurred_on,
                description: r.description,
                containment: r.containment,
                impact: r.impact,
                root_cause: r.root_cause,
                corrective_action: r.corrective_action,
                preventive_action: r.preventive_action,
                disposition: r
                    .disposition
                    .as_deref()
                    .map(Disposition::from_str)
                    .transpose()?,
            },
            order: r.order_ref.map(|o| DeviationOrder {
                id: o.0.id,
                order_number: o.0.order_number,
                batch_no: o.0.batch_no,
            }),
            lots: r
                .lots
                .map(|l| l.0)
                .unwrap_or_default()
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
        })
    }

    async fn check(
        tx: &mut Tx<'_>,
        _id: Option<Uuid>,
        c: &DeviationContent,
    ) -> Result<Refusable<()>, RepoError> {
        if let Some(order_id) = c.order_id
            && !known(tx, "production_orders", &[order_id]).await?
        {
            return Ok(Err(QualityRefusal::OrderNotFound));
        }
        if !known(tx, "lots", &c.lot_ids).await? {
            return Ok(Err(QualityRefusal::LotNotFound));
        }
        Ok(Ok(()))
    }

    async fn insert(
        tx: &mut Tx<'_>,
        number: &str,
        c: &DeviationContent,
        user_id: Uuid,
    ) -> Result<Uuid, RepoError> {
        let t = &c.text;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO deviations (doc_number, created_by, area, severity, title, occurred_on, \
             description, order_id, containment, impact, root_cause, corrective_action, \
             preventive_action, disposition) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) RETURNING id",
        )
        .bind(number)
        .bind(user_id)
        .bind(t.area.as_str())
        .bind(t.severity.as_str())
        .bind(&t.title)
        .bind(t.occurred_on)
        .bind(&t.description)
        .bind(c.order_id)
        .bind(t.containment.as_deref())
        .bind(t.impact.as_deref())
        .bind(t.root_cause.as_deref())
        .bind(t.corrective_action.as_deref())
        .bind(t.preventive_action.as_deref())
        .bind(t.disposition.map(Disposition::as_str))
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        write_lots(tx, id, &c.lot_ids).await?;
        Ok(id)
    }

    async fn write(tx: &mut Tx<'_>, id: Uuid, c: &DeviationContent) -> Result<(), RepoError> {
        let t = &c.text;
        sqlx::query(
            "UPDATE deviations SET area = $2, severity = $3, title = $4, occurred_on = $5, \
             description = $6, order_id = $7, containment = $8, impact = $9, root_cause = $10, \
             corrective_action = $11, preventive_action = $12, disposition = $13, \
             revision = revision + 1 WHERE id = $1",
        )
        .bind(id)
        .bind(t.area.as_str())
        .bind(t.severity.as_str())
        .bind(&t.title)
        .bind(t.occurred_on)
        .bind(&t.description)
        .bind(c.order_id)
        .bind(t.containment.as_deref())
        .bind(t.impact.as_deref())
        .bind(t.root_cause.as_deref())
        .bind(t.corrective_action.as_deref())
        .bind(t.preventive_action.as_deref())
        .bind(t.disposition.map(Disposition::as_str))
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        write_lots(tx, id, &c.lot_ids).await
    }

    async fn approved(
        tx: &mut Tx<'_>,
        case: &Case<Deviation>,
        user_id: Uuid,
    ) -> Result<(), RepoError> {
        if case.body.text.disposition != Some(Disposition::Reject) {
            return Ok(());
        }
        let lots: Vec<Uuid> = sqlx::query_scalar(
            "SELECT l.id FROM lots l JOIN deviations d ON d.id = $1 \
             WHERE l.production_order_id = d.order_id \
             OR EXISTS (SELECT 1 FROM deviation_lots x WHERE x.deviation_id = d.id \
                        AND x.lot_id = l.id) ORDER BY l.id",
        )
        .bind(case.header.id)
        .fetch_all(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        let notes = format!(
            "Phiếu sai lệch {} kết luận loại bỏ: {}",
            case.header.doc_number, case.body.text.title
        );
        for lot in lots {
            reject_lot(tx, lot, &notes, user_id).await?;
        }
        Ok(())
    }
}
