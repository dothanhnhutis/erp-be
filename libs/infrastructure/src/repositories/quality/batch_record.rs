use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        operation_mode::OperationMode,
        production::{ProductionOrderStatus, ProductionType},
        quality::{
            DocStatus, QualityDoc,
            batch_record::{
                BatchLot, BatchMaterial, BatchOrder, BatchRecord, BatchRecordDetail, BatchStep,
                BatchStepPlan, StepSection, took_part, unfinished,
            },
            spec::{Criterion, CriterionKind},
            test_report::judge,
        },
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        quality::{
            QualityRefusal, Refusable,
            batch_record::{BatchRecordFilter, BatchRecordNotes, BatchRecordRepo, StepResult},
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder, Transaction,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{UserCol, accept, sign, spec::CriterionCols, user_json, workflow::Workflow};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, push_contains_any},
        tx::begin_as,
    },
    repositories::{
        catalog::count,
        document_event::fetch_events,
        operation_mode::operation_mode,
        stock::{ITEM_COLUMNS, ItemCols},
    },
};

const DOC_TYPE: &str = "HSL";

const FLOW: Workflow = Workflow {
    doc: QualityDoc::BatchRecord,
    table: "batch_records",
};

const CLEARANCE: [(&str, &str); 3] = [
    (
        "Khu vực sản xuất",
        "Sạch, không còn vật tư, nhãn, hồ sơ của lô trước",
    ),
    (
        "Thiết bị, dụng cụ",
        "Sạch, còn trong hạn vệ sinh, có nhãn tình trạng",
    ),
    (
        "Nguyên liệu, bao bì",
        "Đúng lệnh, đúng mã, đúng lô, đúng lượng đã cân",
    ),
];

#[derive(Clone)]
pub struct PgBatchRecordRepo {
    pool: PgPool,
}

impl PgBatchRecordRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(&self, user_id: Uuid) -> Result<Transaction<'static, Postgres>, RepoError> {
        begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)
    }
}

const RECORD_FROM: &str = "FROM batch_records r JOIN production_orders o ON o.id = r.order_id \
     JOIN boms b ON b.id = o.bom_id JOIN items i ON i.id = o.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id";

static SELECT_RECORD: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT r.id, r.record_number, r.order_id, o.order_number, o.batch_no, \
         o.production_type, o.status AS order_status, o.bom_id, b.version AS bom_version, \
         o.planned_qty_base, o.produced_qty_base, r.revision, r.status, r.notes, r.yield_notes, \
         r.review_notes, r.submitted_at, r.approved_at, r.created_at, r.updated_at, \
         (SELECT count(*) FROM batch_record_steps s WHERE s.record_id = r.id) AS steps_total, \
         (SELECT count(*) FROM batch_record_steps s \
          WHERE s.record_id = r.id AND s.checked_at IS NOT NULL) AS steps_checked, \
         (SELECT count(*) FROM batch_record_steps s \
          WHERE s.record_id = r.id AND NOT s.passed) AS steps_failed, \
         {}, {}, {}, {ITEM_COLUMNS} {RECORD_FROM}",
        user_json("r", "created_by"),
        user_json("r", "submitted_by"),
        user_json("r", "approved_by"),
    )
});

static COUNT_RECORDS: LazyLock<String> = LazyLock::new(|| format!("SELECT count(*) {RECORD_FROM}"));

static SELECT_STEPS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT s.id, s.line_no, s.section, s.name, s.method, s.kind, s.min_value, s.max_value, \
         s.unit, s.expected, s.from_bom, s.value, s.observed, s.passed, s.equipment, \
         s.started_at, s.ended_at, s.done_at, s.checked_at, s.correction_reason, {}, {} \
         FROM batch_record_steps s WHERE s.record_id = $1 ORDER BY s.line_no",
        user_json("s", "done_by"),
        user_json("s", "checked_by"),
    )
});

static SELECT_MATERIALS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH mv AS ( \
             SELECT m.lot_id, -m.qty_base AS qty \
             FROM inventory_movements m \
             JOIN stock_issue_lines gil ON gil.id = m.issue_line_id \
             JOIN production_order_materials pm ON pm.id = gil.production_order_material_id \
             WHERE pm.order_id = $1 \
             UNION ALL \
             SELECT m.lot_id, -m.qty_base \
             FROM inventory_movements m \
             JOIN production_return_lines rl ON rl.id = m.production_return_line_id \
             JOIN production_returns rt ON rt.id = rl.return_id \
             WHERE rt.production_order_id = $1), \
         used AS (SELECT lot_id, sum(qty) AS qty_base FROM mv GROUP BY lot_id HAVING sum(qty) <> 0) \
         SELECT l.id AS lot_id, l.lot_code, v.vendor_lot_code, used.qty_base, {ITEM_COLUMNS} \
         FROM used JOIN lots l ON l.id = used.lot_id JOIN items i ON i.id = l.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id LEFT JOIN vendor_lots v ON v.id = l.vendor_lot_id \
         ORDER BY i.code, l.lot_code"
    )
});

#[derive(sqlx::FromRow)]
struct RecordRow {
    id: Uuid,
    record_number: String,
    order_id: Uuid,
    order_number: String,
    batch_no: String,
    production_type: String,
    order_status: String,
    bom_id: Uuid,
    bom_version: i32,
    planned_qty_base: Decimal,
    produced_qty_base: Option<Decimal>,
    revision: i32,
    status: String,
    notes: Option<String>,
    yield_notes: Option<String>,
    review_notes: Option<String>,
    submitted_at: Option<DateTime<Utc>>,
    approved_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    steps_total: i64,
    steps_checked: i64,
    steps_failed: i64,
    created_by: UserCol,
    submitted_by: Option<UserCol>,
    approved_by: Option<UserCol>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<RecordRow> for BatchRecord {
    type Error = DomainError;
    fn try_from(r: RecordRow) -> Result<Self, Self::Error> {
        Ok(BatchRecord {
            id: r.id,
            record_number: r.record_number,
            order: BatchOrder {
                id: r.order_id,
                order_number: r.order_number,
                batch_no: r.batch_no,
                production_type: ProductionType::from_str(&r.production_type)?,
                status: ProductionOrderStatus::from_str(&r.order_status)?,
                bom_id: r.bom_id,
                bom_version: r.bom_version,
                planned_qty_base: r.planned_qty_base,
                produced_qty_base: r.produced_qty_base,
            },
            item: r.item.try_into()?,
            revision: r.revision,
            status: DocStatus::from_str(&r.status)?,
            steps_total: count(r.steps_total),
            steps_checked: count(r.steps_checked),
            steps_failed: count(r.steps_failed),
            notes: r.notes,
            yield_notes: r.yield_notes,
            review_notes: r.review_notes,
            created_by: r.created_by.0.into(),
            submitted: sign(r.submitted_by, r.submitted_at),
            approved: sign(r.approved_by, r.approved_at),
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct StepRow {
    id: Uuid,
    line_no: i32,
    section: String,
    from_bom: bool,
    value: Option<Decimal>,
    observed: Option<String>,
    passed: Option<bool>,
    equipment: Option<String>,
    started_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
    done_at: Option<DateTime<Utc>>,
    checked_at: Option<DateTime<Utc>>,
    correction_reason: Option<String>,
    done_by: Option<UserCol>,
    checked_by: Option<UserCol>,
    #[sqlx(flatten)]
    criterion: CriterionCols,
}

impl TryFrom<StepRow> for BatchStep {
    type Error = DomainError;
    fn try_from(r: StepRow) -> Result<Self, Self::Error> {
        Ok(BatchStep {
            id: r.id,
            line_no: r.line_no,
            section: StepSection::from_str(&r.section)?,
            criterion: r.criterion.try_into()?,
            from_bom: r.from_bom,
            value: r.value,
            observed: r.observed,
            passed: r.passed,
            equipment: r.equipment,
            started_at: r.started_at,
            ended_at: r.ended_at,
            done: sign(r.done_by, r.done_at),
            checked: sign(r.checked_by, r.checked_at),
            correction_reason: r.correction_reason,
        })
    }
}

#[derive(sqlx::FromRow)]
struct MaterialRow {
    lot_id: Uuid,
    lot_code: String,
    vendor_lot_code: Option<String>,
    qty_base: Decimal,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<MaterialRow> for BatchMaterial {
    type Error = DomainError;
    fn try_from(r: MaterialRow) -> Result<Self, Self::Error> {
        Ok(BatchMaterial {
            item: r.item.try_into()?,
            lot_id: r.lot_id,
            lot_code: r.lot_code,
            vendor_lot_code: r.vendor_lot_code,
            qty_base: r.qty_base,
        })
    }
}

#[derive(sqlx::FromRow)]
struct PlanRow {
    section: String,
    #[sqlx(flatten)]
    criterion: CriterionCols,
}

impl TryFrom<PlanRow> for BatchStepPlan {
    type Error = DomainError;
    fn try_from(r: PlanRow) -> Result<Self, Self::Error> {
        Ok(BatchStepPlan {
            section: StepSection::from_str(&r.section)?,
            criterion: r.criterion.try_into()?,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &BatchRecordFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "r.record_number",
                "o.order_number",
                "o.batch_no",
                "i.code",
                "i.name",
            ],
            q,
        );
    }
    if let Some(order_id) = f.order_id {
        cond.next(qb).push("r.order_id = ").push_bind(order_id);
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("o.item_id = ").push_bind(item_id);
    }
    if let Some(status) = f.status {
        cond.next(qb).push("r.status = ").push_bind(status.as_str());
    }
}

async fn fetch_plan(
    conn: &mut PgConnection,
    bom_id: Uuid,
) -> Result<Vec<BatchStepPlan>, RepoError> {
    let rows: Vec<PlanRow> = sqlx::query_as(
        "SELECT section, name, method, kind, min_value, max_value, unit, expected \
         FROM bom_steps WHERE bom_id = $1 ORDER BY line_no",
    )
    .bind(bom_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(BatchStepPlan::try_from)
        .collect::<Result<_, _>>()?)
}

async fn fetch_steps(conn: &mut PgConnection, id: Uuid) -> Result<Vec<BatchStep>, RepoError> {
    let rows: Vec<StepRow> = sqlx::query_as(SELECT_STEPS.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(BatchStep::try_from)
        .collect::<Result<_, _>>()?)
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<BatchRecordDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_RECORD.as_str());
    qb.push(" WHERE r.id = ").push_bind(id);
    let row: Option<RecordRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let order_id = row.order_id;
    let lots: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, lot_code FROM lots WHERE production_order_id = $1 ORDER BY lot_code",
    )
    .bind(order_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let materials: Vec<MaterialRow> = sqlx::query_as(SELECT_MATERIALS.as_str())
        .bind(order_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(BatchRecordDetail {
        record: row.try_into()?,
        lots: lots
            .into_iter()
            .map(|(id, lot_code)| BatchLot { id, lot_code })
            .collect(),
        steps: fetch_steps(conn, id).await?,
        materials: materials
            .into_iter()
            .map(BatchMaterial::try_from)
            .collect::<Result<_, _>>()?,
        events: fetch_events(conn, FLOW.doc.document_type(), id).await?,
    }))
}

async fn finish(
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Refusable<BatchRecordDetail>, RepoError> {
    let detail = fetch_detail(&mut tx, id)
        .await?
        .ok_or(RepoError::NotFound)?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Ok(detail))
}

fn qualitative(section: StepSection, name: &str, expected: &str) -> BatchStepPlan {
    BatchStepPlan {
        section,
        criterion: Criterion {
            name: name.to_owned(),
            method: None,
            kind: CriterionKind::Qualitative,
            min_value: None,
            max_value: None,
            unit: None,
            expected: Some(expected.to_owned()),
        },
    }
}

fn default_steps(phases: &[String]) -> Vec<BatchStepPlan> {
    let mut steps: Vec<BatchStepPlan> = CLEARANCE
        .iter()
        .map(|(name, expected)| qualitative(StepSection::Clearance, name, expected))
        .collect();
    if phases.is_empty() {
        steps.push(qualitative(
            StepSection::Step,
            "Chiết rót – đóng gói",
            "Thực hiện theo mô tả quy trình trong lệnh",
        ));
    }
    steps.extend(phases.iter().map(|code| {
        qualitative(
            StepSection::Step,
            &format!("Pha {code}"),
            "Thực hiện theo mô tả quy trình trong lệnh",
        )
    }));
    steps
}

async fn starting_steps(
    conn: &mut PgConnection,
    bom_id: Uuid,
) -> Result<(bool, Vec<BatchStepPlan>), RepoError> {
    let plan = fetch_plan(conn, bom_id).await?;
    if !plan.is_empty() {
        return Ok((true, plan));
    }
    let phases: Vec<String> =
        sqlx::query_scalar("SELECT code FROM bom_phases WHERE bom_id = $1 ORDER BY seq")
            .bind(bom_id)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    Ok((false, default_steps(&phases)))
}

async fn insert_step(
    tx: &mut Transaction<'_, Postgres>,
    record_id: Uuid,
    from_bom: bool,
    step: &BatchStepPlan,
) -> Result<(), RepoError> {
    let c = &step.criterion;
    sqlx::query(
        "INSERT INTO batch_record_steps \
         (record_id, line_no, section, name, method, kind, min_value, max_value, unit, expected, \
          from_bom) \
         SELECT $1, COALESCE(max(line_no), 0) + 1, $2, $3, $4, $5, $6, $7, $8, $9, $10 \
         FROM batch_record_steps WHERE record_id = $1",
    )
    .bind(record_id)
    .bind(step.section.as_str())
    .bind(&c.name)
    .bind(c.method.as_deref())
    .bind(c.kind.as_str())
    .bind(c.min_value)
    .bind(c.max_value)
    .bind(c.unit.as_deref())
    .bind(c.expected.as_deref())
    .bind(from_bom)
    .execute(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn has_deviation(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<bool, RepoError> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM deviations d JOIN batch_records r ON r.order_id = d.order_id \
         WHERE r.id = $1 AND d.status <> 'CANCELLED')",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await
    .map_err(map_sqlx_error)
}

async fn draft_step(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    step_id: Uuid,
) -> Result<Refusable<BatchStep>, RepoError> {
    accept!(FLOW.lock_draft(tx, id).await?);
    Ok(fetch_steps(tx, id)
        .await?
        .into_iter()
        .find(|s| s.id == step_id)
        .ok_or(QualityRefusal::StepNotFound))
}

impl BatchRecordRepo for PgBatchRecordRepo {
    async fn plan(&self, bom_id: Uuid) -> Result<Option<Vec<BatchStepPlan>>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM boms WHERE id = $1)")
            .bind(bom_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        if !known {
            return Ok(None);
        }
        Ok(Some(fetch_plan(&mut conn, bom_id).await?))
    }

    async fn replace_plan(
        &self,
        bom_id: Uuid,
        revision: i32,
        steps: Vec<BatchStepPlan>,
        user_id: Uuid,
    ) -> Result<Refusable<Vec<BatchStepPlan>>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let bom: Option<(i32, bool)> = sqlx::query_as(
            "SELECT revision, status = 'DRAFT' AND submitted_at IS NULL FROM boms \
             WHERE id = $1 FOR UPDATE",
        )
        .bind(bom_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        match bom {
            None => return Ok(Err(QualityRefusal::NotFound)),
            Some((_, false)) => return Ok(Err(QualityRefusal::BomLocked)),
            Some((current, true)) if current != revision => {
                return Ok(Err(QualityRefusal::Stale));
            }
            Some(_) => {}
        }
        sqlx::query("DELETE FROM bom_steps WHERE bom_id = $1")
            .bind(bom_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        for (line_no, step) in (1..).zip(&steps) {
            let c = &step.criterion;
            sqlx::query(
                "INSERT INTO bom_steps (bom_id, line_no, section, name, method, kind, min_value, \
                 max_value, unit, expected) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            )
            .bind(bom_id)
            .bind(line_no)
            .bind(step.section.as_str())
            .bind(&c.name)
            .bind(c.method.as_deref())
            .bind(c.kind.as_str())
            .bind(c.min_value)
            .bind(c.max_value)
            .bind(c.unit.as_deref())
            .bind(c.expected.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        }
        sqlx::query("UPDATE boms SET updated_at = now() WHERE id = $1")
            .bind(bom_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let saved = fetch_plan(&mut tx, bom_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(Ok(saved))
    }

    async fn list(
        &self,
        filter: &BatchRecordFilter,
        page: PageRequest,
    ) -> Result<Paged<BatchRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(COUNT_RECORDS.as_str());
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_RECORD.as_str());
        push_filters(&mut rows, filter);
        rows.push(" ORDER BY r.created_at DESC, r.id DESC LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let rows: Vec<RecordRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: rows
                .into_iter()
                .map(BatchRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<BatchRecordDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        order_id: Uuid,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let order: Option<(String, Uuid)> =
            sqlx::query_as("SELECT status, bom_id FROM production_orders WHERE id = $1 FOR UPDATE")
                .bind(order_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        let Some((status, bom_id)) = order else {
            return Ok(Err(QualityRefusal::OrderNotFound));
        };
        let status = ProductionOrderStatus::from_str(&status)?;
        if matches!(
            status,
            ProductionOrderStatus::Draft | ProductionOrderStatus::Cancelled
        ) {
            return Ok(Err(QualityRefusal::OrderWrongStatus(status)));
        }
        let existing: Option<String> =
            sqlx::query_scalar("SELECT record_number FROM batch_records WHERE order_id = $1")
                .bind(order_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if let Some(number) = existing {
            return Ok(Err(QualityRefusal::RecordExists(number)));
        }
        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO batch_records (record_number, order_id, created_by) \
             VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(&number)
        .bind(order_id)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let (from_bom, steps) = starting_steps(&mut tx, bom_id).await?;
        for step in &steps {
            insert_step(&mut tx, id, from_bom, step).await?;
        }
        finish(tx, id).await
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        notes: BatchRecordNotes,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        accept!(
            FLOW.lock_draft(&mut tx, id)
                .await?
                .and_then(|d| d.at_revision(revision))
        );
        sqlx::query(
            "UPDATE batch_records SET notes = $2, yield_notes = $3, revision = revision + 1 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(notes.notes.as_deref())
        .bind(notes.yield_notes.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }

    async fn add_step(
        &self,
        id: Uuid,
        step: BatchStepPlan,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        accept!(FLOW.lock_draft(&mut tx, id).await?);
        insert_step(&mut tx, id, false, &step).await?;
        finish(tx, id).await
    }

    async fn remove_step(
        &self,
        id: Uuid,
        step_id: Uuid,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let step = accept!(draft_step(&mut tx, id, step_id).await?);
        if step.from_bom || step.done.is_some() {
            return Ok(Err(QualityRefusal::StepKept));
        }
        sqlx::query("DELETE FROM batch_record_steps WHERE id = $1")
            .bind(step_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }

    async fn record_step(
        &self,
        id: Uuid,
        step_id: Uuid,
        result: StepResult,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let step = accept!(draft_step(&mut tx, id, step_id).await?);
        if step.done.is_some() && result.correction_reason.is_none() {
            return Ok(Err(QualityRefusal::ReasonNeeded));
        }
        let (value, passed) = judge(&step.criterion, result.value, result.passed);
        let Some(passed) = passed else {
            return Ok(Err(QualityRefusal::Incomplete(vec![format!(
                "kết quả \"{}\"",
                step.criterion.name
            )])));
        };
        if !passed && result.observed.is_none() {
            return Ok(Err(QualityRefusal::FailureUnexplained));
        }
        sqlx::query(
            "UPDATE batch_record_steps SET value = $2, observed = $3, passed = $4, \
             equipment = $5, started_at = $6, ended_at = $7, correction_reason = $8, \
             done_by = $9, done_at = clock_timestamp(), checked_by = NULL, checked_at = NULL \
             WHERE id = $1",
        )
        .bind(step_id)
        .bind(value)
        .bind(result.observed.as_deref())
        .bind(passed)
        .bind(result.equipment.as_deref())
        .bind(result.started_at)
        .bind(result.ended_at)
        .bind(step.done.and(result.correction_reason))
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }

    async fn check_step(
        &self,
        id: Uuid,
        step_id: Uuid,
        done_at: DateTime<Utc>,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        let step = accept!(draft_step(&mut tx, id, step_id).await?);
        let Some(done) = step.done else {
            return Ok(Err(QualityRefusal::StepNotDone));
        };
        if done.at != done_at || step.checked.is_some() {
            return Ok(Err(QualityRefusal::Stale));
        }
        if done.by.id == user_id {
            return Ok(Err(QualityRefusal::SelfCheck));
        }
        sqlx::query(
            "UPDATE batch_record_steps SET checked_by = $2, checked_at = now() WHERE id = $1",
        )
        .bind(step_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        finish(tx, id).await
    }

    async fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        accept!(FLOW.lock_draft(&mut tx, id).await?);
        let status: String = sqlx::query_scalar(
            "SELECT o.status FROM production_orders o JOIN batch_records r ON r.order_id = o.id \
             WHERE r.id = $1 FOR SHARE OF o",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let steps = fetch_steps(&mut tx, id).await?;
        let mut missing = unfinished(ProductionOrderStatus::from_str(&status)?, &steps);
        if operation_mode(&mut tx).await? == OperationMode::Gmp
            && steps.iter().any(|s| s.passed == Some(false))
            && !has_deviation(&mut tx, id).await?
        {
            missing.push("phiếu sai lệch của lệnh cho các bước không đạt".to_owned());
        }
        if !missing.is_empty() {
            return Ok(Err(QualityRefusal::Incomplete(missing)));
        }
        FLOW.submit(&mut tx, id, user_id).await?;
        finish(tx, id).await
    }

    async fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        accept!(FLOW.approve(&mut tx, id, revision, user_id).await?);
        if took_part(&fetch_steps(&mut tx, id).await?, user_id) {
            return Ok(Err(QualityRefusal::Participated));
        }
        finish(tx, id).await
    }

    async fn reject(
        &self,
        id: Uuid,
        reason: String,
        user_id: Uuid,
    ) -> Result<Refusable<BatchRecordDetail>, RepoError> {
        let mut tx = self.begin(user_id).await?;
        accept!(FLOW.reject(&mut tx, id, &reason, user_id).await?);
        finish(tx, id).await
    }
}
