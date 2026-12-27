use std::{collections::HashMap, str::FromStr};

use domain::{
    entities::{
        document_event::{DocumentAction, DocumentType},
        item::ItemType,
        notification::{NotificationEntity, NotificationType},
        production::{
            BomDetail, BomLineRecord, BomPeriod, BomPhaseRecord, BomProblem, BomRecord, BomStatus,
            ProductionType, StructureLine, check_bom_structure,
        },
        purchase_order::UserRef,
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        bom::{
            BomContent, BomFilter, BomPatch, BomRepo, BomSort, BomWrite, CHK_BOM_LINES_NO_CYCLE,
            NewBom,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder, Transaction,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::{
        catalog::{
            count,
            item::{UnitRejection, resolve_unit},
        },
        document_event::{fetch_events, record_event},
        notification,
        stock::{ItemCols, user_ref},
    },
};

#[derive(Clone)]
pub struct PgBomRepo {
    pool: PgPool,
}

impl PgBomRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_BOM: &str = "SELECT b.id, b.production_type, b.version, b.revision, b.output_qty, b.uom_id, \
     b.uom_code, b.uom_name, b.conversion_factor, b.output_qty_base, b.yield_rate, b.status, \
     b.effective_from, b.effective_to, b.notes, b.review_notes, b.submitted_at, b.approved_at, \
     b.obsoleted_at, b.created_at, b.updated_at, \
     (SELECT count(*) FROM bom_lines x WHERE x.bom_id = b.id) AS line_count, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     su.id AS submitted_by_id, su.username AS submitted_by_username, \
     su.email AS submitted_by_email, \
     au.id AS approved_by_id, au.username AS approved_by_username, \
     au.email AS approved_by_email, \
     ou.id AS obsoleted_by_id, ou.username AS obsoleted_by_username, \
     ou.email AS obsoleted_by_email, \
     i.id AS item_id, i.code AS item_code, i.name AS item_name, i.item_type, \
     i.is_active AS item_is_active, bu.code AS base_uom_code \
     FROM boms b \
     JOIN items i ON i.id = b.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id \
     JOIN users cu ON cu.id = b.created_by \
     LEFT JOIN users su ON su.id = b.submitted_by \
     LEFT JOIN users au ON au.id = b.approved_by \
     LEFT JOIN users ou ON ou.id = b.obsoleted_by";

const SELECT_PHASES: &str = "SELECT id, seq, code FROM bom_phases \
     WHERE bom_id = $1 ORDER BY seq";

const SELECT_LINES: &str = "SELECT bl.id, bl.line_no, ph.code AS phase_code, bl.uom_id, \
     bl.uom_code, bl.uom_name, bl.conversion_factor, bl.qty, bl.qty_base, bl.scrap_rate, \
     bl.notes, i.is_stock_tracked, \
     i.id AS item_id, i.code AS item_code, i.name AS item_name, i.item_type, \
     i.is_active AS item_is_active, bu.code AS base_uom_code \
     FROM bom_lines bl \
     LEFT JOIN bom_phases ph ON ph.id = bl.phase_id \
     JOIN items i ON i.id = bl.component_item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id \
     WHERE bl.bom_id = $1 ORDER BY ph.seq NULLS FIRST, bl.line_no";

#[derive(sqlx::FromRow)]
struct BomRow {
    id: Uuid,
    production_type: String,
    version: i32,
    revision: i32,
    output_qty: Decimal,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    output_qty_base: Decimal,
    yield_rate: Decimal,
    status: String,
    effective_from: NaiveDate,
    effective_to: Option<NaiveDate>,
    notes: Option<String>,
    review_notes: Option<String>,
    submitted_at: Option<DateTime<Utc>>,
    approved_at: Option<DateTime<Utc>>,
    obsoleted_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    submitted_by_id: Option<Uuid>,
    submitted_by_username: Option<String>,
    submitted_by_email: Option<String>,
    approved_by_id: Option<Uuid>,
    approved_by_username: Option<String>,
    approved_by_email: Option<String>,
    obsoleted_by_id: Option<Uuid>,
    obsoleted_by_username: Option<String>,
    obsoleted_by_email: Option<String>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<BomRow> for BomRecord {
    type Error = DomainError;
    fn try_from(r: BomRow) -> Result<Self, Self::Error> {
        Ok(BomRecord {
            id: r.id,
            item: r.item.try_into()?,
            production_type: ProductionType::from_str(&r.production_type)?,
            version: r.version,
            revision: r.revision,
            output_qty: r.output_qty,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            output_qty_base: r.output_qty_base,
            yield_rate: r.yield_rate,
            status: BomStatus::from_str(&r.status)?,
            effective_from: r.effective_from,
            effective_to: r.effective_to,
            notes: r.notes,
            line_count: count(r.line_count),
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            submitted_by: user_ref(
                r.submitted_by_id,
                r.submitted_by_username,
                r.submitted_by_email,
            ),
            submitted_at: r.submitted_at,
            approved_by: user_ref(
                r.approved_by_id,
                r.approved_by_username,
                r.approved_by_email,
            ),
            approved_at: r.approved_at,
            review_notes: r.review_notes,
            obsoleted_by: user_ref(
                r.obsoleted_by_id,
                r.obsoleted_by_username,
                r.obsoleted_by_email,
            ),
            obsoleted_at: r.obsoleted_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LineRow {
    id: Uuid,
    line_no: i32,
    phase_code: Option<String>,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    scrap_rate: Decimal,
    notes: Option<String>,
    is_stock_tracked: bool,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<LineRow> for BomLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        Ok(BomLineRecord {
            id: r.id,
            line_no: r.line_no,
            phase_code: r.phase_code,
            component: r.item.try_into()?,
            is_stock_tracked: r.is_stock_tracked,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            qty: r.qty,
            qty_base: r.qty_base,
            scrap_rate: r.scrap_rate,
            notes: r.notes,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &BomFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["i.code", "i.name", "b.notes"], q);
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("b.item_id = ").push_bind(item_id);
    }
    if let Some(component) = f.component_item_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM bom_lines x WHERE x.bom_id = b.id \
                 AND x.component_item_id = ",
            )
            .push_bind(component)
            .push(")");
    }
    if let Some(t) = f.production_type {
        cond.next(qb)
            .push("b.production_type = ")
            .push_bind(t.as_str());
    }
    if let Some(status) = f.status {
        cond.next(qb).push("b.status = ").push_bind(status.as_str());
    }
    match f.submitted {
        Some(true) => {
            cond.next(qb)
                .push("b.status = 'DRAFT' AND b.submitted_at IS NOT NULL");
        }
        Some(false) => {
            cond.next(qb)
                .push("b.status = 'DRAFT' AND b.submitted_at IS NULL");
        }
        None => {}
    }
    if let Some(on) = f.effective_on {
        cond.next(qb)
            .push("b.status = 'ACTIVE' AND daterange(b.effective_from, b.effective_to, '[)') @> ")
            .push_bind(on)
            .push("::DATE");
    }
}

fn bom_order_by(f: &BomFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            BomSort::ItemCode => ("i.code", ""),
            BomSort::Version => ("b.version", ""),
            BomSort::Status => (
                "CASE b.status WHEN 'DRAFT' THEN 0 WHEN 'ACTIVE' THEN 1 ELSE 2 END",
                "",
            ),
            BomSort::EffectiveFrom => ("b.effective_from", ""),
            BomSort::CreatedAt => ("b.created_at", ""),
            BomSort::UpdatedAt => ("b.updated_at", ""),
        },
        "b.id",
    )
}

async fn fetch_record(conn: &mut PgConnection, id: Uuid) -> Result<Option<BomRecord>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_BOM);
    qb.push(" WHERE b.id = ").push_bind(id);
    let row: Option<BomRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    row.map(BomRecord::try_from)
        .transpose()
        .map_err(RepoError::from)
}

pub(crate) async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<BomDetail>, RepoError> {
    let Some(bom) = fetch_record(conn, id).await? else {
        return Ok(None);
    };
    let phases: Vec<(Uuid, i32, String)> = sqlx::query_as(SELECT_PHASES)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let lines: Vec<LineRow> = sqlx::query_as(SELECT_LINES)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let process_doc: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT process_doc FROM boms WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    let supersedes: Vec<(Uuid, i32, NaiveDate, Option<NaiveDate>)> =
        if bom.status == BomStatus::Draft {
            sqlx::query_as(
                "SELECT id, version, effective_from, effective_to FROM boms \
             WHERE item_id = $1 AND status = 'ACTIVE' AND id <> $2 AND effective_from < $3 \
             AND daterange(effective_from, effective_to, '[)') && daterange($3, $4, '[)') \
             ORDER BY effective_from",
            )
            .bind(bom.item.id)
            .bind(id)
            .bind(bom.effective_from)
            .bind(bom.effective_to)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?
        } else {
            Vec::new()
        };
    let events = fetch_events(conn, DocumentType::Bom, id).await?;
    Ok(Some(BomDetail {
        supersedes: supersedes
            .into_iter()
            .map(|(id, version, effective_from, effective_to)| BomPeriod {
                id,
                version,
                effective_from,
                effective_to,
            })
            .collect(),
        bom,
        phases: phases
            .into_iter()
            .map(|(id, seq, code)| BomPhaseRecord { id, seq, code })
            .collect(),
        lines: lines
            .into_iter()
            .map(BomLineRecord::try_from)
            .collect::<Result<_, _>>()?,
        process_doc,
        events,
    }))
}

async fn blocking_active(
    conn: &mut PgConnection,
    item_id: Uuid,
    from: NaiveDate,
    to: Option<NaiveDate>,
) -> Result<Vec<BomRecord>, RepoError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM boms WHERE item_id = $1 AND status = 'ACTIVE' AND effective_from >= $2 \
         AND daterange(effective_from, effective_to, '[)') && daterange($2, $3, '[)') \
         ORDER BY effective_from",
    )
    .bind(item_id)
    .bind(from)
    .bind(to)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.extend(fetch_record(conn, id).await?);
    }
    Ok(out)
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<BomDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

struct LockedBom {
    item_id: Uuid,
    production_type: ProductionType,
    status: BomStatus,
    submitted_by: Option<Uuid>,
    created_by: Uuid,
    effective_from: NaiveDate,
    effective_to: Option<NaiveDate>,
    revision: i32,
}

type LockedBomRow = (
    Uuid,
    String,
    String,
    Option<Uuid>,
    Uuid,
    NaiveDate,
    Option<NaiveDate>,
    i32,
);

async fn lock_bom(conn: &mut PgConnection, id: Uuid) -> Result<Option<LockedBom>, RepoError> {
    let row: Option<LockedBomRow> = sqlx::query_as(
        "SELECT item_id, production_type, status, submitted_by, created_by, \
         effective_from, effective_to, revision FROM boms WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(
        |(item_id, t, status, submitted_by, created_by, effective_from, effective_to, revision)| {
            Ok(LockedBom {
                item_id,
                production_type: ProductionType::from_str(&t)?,
                status: BomStatus::from_str(&status)?,
                submitted_by,
                created_by,
                effective_from,
                effective_to,
                revision,
            })
        },
    )
    .transpose()
}

async fn lock_draft(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Result<LockedBom, BomWrite<()>>, RepoError> {
    Ok(match lock_bom(conn, id).await? {
        None => Err(BomWrite::NotFound),
        Some(b) if b.status != BomStatus::Draft => Err(BomWrite::WrongStatus(b.status)),
        Some(b) => Ok(b),
    })
}

async fn lock_editable(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Result<LockedBom, BomWrite<()>>, RepoError> {
    Ok(match lock_draft(conn, id).await? {
        Ok(b) if b.submitted_by.is_some() => Err(BomWrite::AlreadySubmitted),
        other => other,
    })
}

async fn lock_revision(
    conn: &mut PgConnection,
    id: Uuid,
    revision: i32,
) -> Result<Result<LockedBom, BomWrite<()>>, RepoError> {
    Ok(match lock_editable(conn, id).await? {
        Ok(b) if b.revision != revision => Err(BomWrite::Stale),
        other => other,
    })
}

fn retype<T>(w: BomWrite<()>) -> BomWrite<T> {
    match w {
        BomWrite::Done(()) => unreachable!("chỉ đổi kiểu cho kết quả lỗi"),
        BomWrite::NotFound => BomWrite::NotFound,
        BomWrite::WrongStatus(s) => BomWrite::WrongStatus(s),
        BomWrite::Stale => BomWrite::Stale,
        BomWrite::Rejected(p) => BomWrite::Rejected(p),
        BomWrite::NotSubmitted => BomWrite::NotSubmitted,
        BomWrite::AlreadySubmitted => BomWrite::AlreadySubmitted,
        BomWrite::SelfApproval => BomWrite::SelfApproval,
        BomWrite::Overlap(o) => BomWrite::Overlap(o),
        BomWrite::Cycle => BomWrite::Cycle,
        BomWrite::InvalidPeriod => BomWrite::InvalidPeriod,
    }
}

fn cycle_or<T>(e: RepoError) -> Result<BomWrite<T>, RepoError> {
    match e {
        RepoError::CheckViolation(c) if c == CHK_BOM_LINES_NO_CYCLE => Ok(BomWrite::Cycle),
        e => Err(e),
    }
}

async fn lock_output_item(
    conn: &mut PgConnection,
    item_id: Uuid,
) -> Result<Option<(ItemType, bool, bool, Uuid)>, RepoError> {
    let row: Option<(String, bool, bool, Uuid)> = sqlx::query_as(
        "SELECT item_type, is_active, is_stock_tracked, base_uom_id FROM items \
         WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(item_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|(t, active, tracked, base)| Ok((ItemType::from_str(&t)?, active, tracked, base)))
        .transpose()
        .map_err(|e: DomainError| RepoError::from(e))
}

async fn output_unit(
    conn: &mut PgConnection,
    item_id: Uuid,
    uom_id: Uuid,
) -> Result<Result<(Uuid, String, String, Decimal), BomProblem>, RepoError> {
    Ok(match resolve_unit(conn, item_id, uom_id).await? {
        Ok(u) => Ok((uom_id, u.uom_code, u.uom_name, u.factor)),
        Err(UnitRejection::NotUsable) => Err(BomProblem::UomNotUsable),
        Err(UnitRejection::FactorTooPrecise) => Err(BomProblem::FactorTooPrecise),
    })
}

struct ResolvedLine {
    phase_code: Option<String>,
    component_item_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    factor: Decimal,
    qty: Decimal,
    scrap_rate: Decimal,
    notes: Option<String>,
}

async fn write_content(
    tx: &mut Transaction<'_, Postgres>,
    bom_id: Uuid,
    output_item_id: Uuid,
    production_type: ProductionType,
    content: BomContent,
) -> Result<Result<(), Vec<BomProblem>>, RepoError> {
    let ids: Vec<Uuid> = content.lines.iter().map(|l| l.component_item_id).collect();
    let items: HashMap<Uuid, (ItemType, bool, Uuid)> =
        sqlx::query_as::<_, (Uuid, String, bool, Uuid)>(
            "SELECT id, item_type, is_active, base_uom_id FROM items WHERE id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&mut **tx)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .map(|(id, t, active, base)| Ok((id, (ItemType::from_str(&t)?, active, base))))
        .collect::<Result<_, DomainError>>()?;

    let mut problems = Vec::new();
    let mut structure = Vec::new();
    let mut resolved = Vec::new();
    for (line, l) in (1..).zip(&content.lines) {
        let Some((item_type, active, base_uom)) = items.get(&l.component_item_id).copied() else {
            problems.push(BomProblem::ComponentNotFound { line });
            continue;
        };
        structure.push(StructureLine {
            phase_code: l.phase_code.as_deref(),
            component_type: item_type,
        });
        if !active {
            problems.push(BomProblem::ComponentInactive { line });
        }
        if l.component_item_id == output_item_id {
            problems.push(BomProblem::ComponentIsOutput { line });
        }
        let uom_id = l.uom_id.unwrap_or(base_uom);
        match resolve_unit(tx, l.component_item_id, uom_id).await? {
            Ok(u) => resolved.push(ResolvedLine {
                phase_code: l.phase_code.clone(),
                component_item_id: l.component_item_id,
                uom_id,
                uom_code: u.uom_code,
                uom_name: u.uom_name,
                factor: u.factor,
                qty: l.qty,
                scrap_rate: l.scrap_rate,
                notes: l.notes.clone(),
            }),
            Err(UnitRejection::NotUsable) => problems.push(BomProblem::LineUomNotUsable { line }),
            Err(UnitRejection::FactorTooPrecise) => {
                problems.push(BomProblem::LineFactorTooPrecise { line })
            }
        }
    }
    if structure.len() == content.lines.len() {
        let codes: Vec<&str> = content.phases.iter().map(|p| p.code.as_str()).collect();
        problems.extend(check_bom_structure(production_type, &codes, &structure));
    }
    if !problems.is_empty() {
        return Ok(Err(problems));
    }

    for sql in [
        "DELETE FROM bom_lines WHERE bom_id = $1",
        "DELETE FROM bom_phases WHERE bom_id = $1",
    ] {
        sqlx::query(sql)
            .bind(bom_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
    }
    let mut phase_ids: HashMap<String, Uuid> = HashMap::new();
    for (seq, p) in (1..).zip(&content.phases) {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO bom_phases (bom_id, seq, code) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(bom_id)
        .bind(seq)
        .bind(&p.code)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        phase_ids.insert(p.code.clone(), id);
    }
    for (line_no, l) in (1..).zip(&resolved) {
        let phase_id = l
            .phase_code
            .as_ref()
            .and_then(|c| phase_ids.get(c))
            .copied();
        sqlx::query(
            "INSERT INTO bom_lines (bom_id, line_no, phase_id, component_item_id, uom_id, \
             uom_code, uom_name, conversion_factor, qty, scrap_rate, notes) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(bom_id)
        .bind(line_no)
        .bind(phase_id)
        .bind(l.component_item_id)
        .bind(l.uom_id)
        .bind(&l.uom_code)
        .bind(&l.uom_name)
        .bind(l.factor)
        .bind(l.qty)
        .bind(l.scrap_rate)
        .bind(l.notes.as_deref())
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    }
    sqlx::query("UPDATE boms SET process_doc = $2 WHERE id = $1")
        .bind(bom_id)
        .bind(&content.process_doc)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Ok(()))
}

async fn next_version(conn: &mut PgConnection, item_id: Uuid) -> Result<i32, RepoError> {
    sqlx::query_scalar("SELECT COALESCE(max(version), 0) + 1 FROM boms WHERE item_id = $1")
        .bind(item_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

impl BomRepo for PgBomRepo {
    async fn list(
        &self,
        filter: &BomFilter,
        page: PageRequest,
    ) -> Result<Paged<BomRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM boms b JOIN items i ON i.id = b.item_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_BOM);
        push_filters(&mut rows, filter);
        rows.push(bom_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<BomRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(BomRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<BomDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(&self, bom: NewBom, actor: &str) -> Result<BomWrite<BomDetail>, RepoError> {
        if bom.effective_to.is_some_and(|to| to <= bom.effective_from) {
            return Ok(BomWrite::InvalidPeriod);
        }
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some((item_type, active, tracked, base_uom)) =
            lock_output_item(&mut tx, bom.item_id).await?
        else {
            return Ok(BomWrite::Rejected(vec![BomProblem::ItemNotFound]));
        };
        let mut problems = Vec::new();
        if !active || !tracked {
            problems.push(BomProblem::ItemNotUsable);
        }
        if !bom.production_type.allows_output(item_type) {
            problems.push(BomProblem::OutputTypeNotAllowed(item_type));
        }
        let unit = output_unit(&mut tx, bom.item_id, bom.uom_id.unwrap_or(base_uom)).await?;
        let (uom_id, uom_code, uom_name, factor) = match unit {
            Ok(u) => u,
            Err(p) => {
                problems.push(p);
                return Ok(BomWrite::Rejected(problems));
            }
        };
        if !problems.is_empty() {
            return Ok(BomWrite::Rejected(problems));
        }
        let blocking =
            blocking_active(&mut tx, bom.item_id, bom.effective_from, bom.effective_to).await?;
        if !blocking.is_empty() {
            return Ok(BomWrite::Overlap(blocking));
        }
        let version = next_version(&mut tx, bom.item_id).await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO boms (item_id, production_type, version, output_qty, uom_id, uom_code, \
             uom_name, conversion_factor, yield_rate, effective_from, effective_to, notes, \
             created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
             RETURNING id",
        )
        .bind(bom.item_id)
        .bind(bom.production_type.as_str())
        .bind(version)
        .bind(bom.output_qty)
        .bind(uom_id)
        .bind(&uom_code)
        .bind(&uom_name)
        .bind(factor)
        .bind(bom.yield_rate)
        .bind(bom.effective_from)
        .bind(bom.effective_to)
        .bind(bom.notes.as_deref())
        .bind(bom.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        match write_content(&mut tx, id, bom.item_id, bom.production_type, bom.content).await {
            Ok(Ok(())) => {}
            Ok(Err(problems)) => return Ok(BomWrite::Rejected(problems)),
            Err(e) => return cycle_or(e),
        }
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        revision: i32,
        patch: BomPatch,
        actor: &str,
    ) -> Result<BomWrite<BomDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_revision(&mut tx, id, revision).await? {
            Ok(b) => b,
            Err(w) => return Ok(retype(w)),
        };
        let from = patch.effective_from.unwrap_or(locked.effective_from);
        let to = patch.effective_to.unwrap_or(locked.effective_to);
        if to.is_some_and(|to| to <= from) {
            return Ok(BomWrite::InvalidPeriod);
        }
        if from != locked.effective_from || to != locked.effective_to {
            let blocking = blocking_active(&mut tx, locked.item_id, from, to).await?;
            if !blocking.is_empty() {
                return Ok(BomWrite::Overlap(blocking));
            }
        }
        let unit = match patch.uom_id {
            None => None,
            Some(uom_id) => match output_unit(&mut tx, locked.item_id, uom_id).await? {
                Ok(u) => Some(u),
                Err(p) => return Ok(BomWrite::Rejected(vec![p])),
            },
        };
        sqlx::query(
            "UPDATE boms SET output_qty = COALESCE($2, output_qty), \
             uom_id = COALESCE($3, uom_id), uom_code = COALESCE($4, uom_code), \
             uom_name = COALESCE($5, uom_name), \
             conversion_factor = COALESCE($6, conversion_factor), \
             yield_rate = COALESCE($7, yield_rate), effective_from = $8, effective_to = $9, \
             notes = CASE WHEN $10 THEN $11 ELSE notes END WHERE id = $1",
        )
        .bind(id)
        .bind(patch.output_qty)
        .bind(unit.as_ref().map(|u| u.0))
        .bind(unit.as_ref().map(|u| u.1.as_str()))
        .bind(unit.as_ref().map(|u| u.2.as_str()))
        .bind(unit.as_ref().map(|u| u.3))
        .bind(patch.yield_rate)
        .bind(from)
        .bind(to)
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(detail))
    }

    async fn replace_content(
        &self,
        id: Uuid,
        revision: i32,
        content: BomContent,
        actor: &str,
    ) -> Result<BomWrite<BomDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_revision(&mut tx, id, revision).await? {
            Ok(b) => b,
            Err(w) => return Ok(retype(w)),
        };
        match write_content(&mut tx, id, locked.item_id, locked.production_type, content).await {
            Ok(Ok(())) => {}
            Ok(Err(problems)) => return Ok(BomWrite::Rejected(problems)),
            Err(e) => return cycle_or(e),
        }
        sqlx::query("UPDATE boms SET updated_at = now() WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<BomWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_editable(&mut tx, id).await? {
            return Ok(w);
        }
        for sql in [
            "DELETE FROM bom_lines WHERE bom_id = $1",
            "DELETE FROM bom_phases WHERE bom_id = $1",
            "DELETE FROM boms WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(()))
    }

    async fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<BomWrite<BomDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_editable(&mut tx, id).await? {
            Ok(b) => b,
            Err(w) => return Ok(retype(w)),
        };
        let lines: i64 = sqlx::query_scalar("SELECT count(*) FROM bom_lines WHERE bom_id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if lines == 0 {
            return Ok(BomWrite::Rejected(vec![BomProblem::NoLines]));
        }
        let blocking = blocking_active(
            &mut tx,
            locked.item_id,
            locked.effective_from,
            locked.effective_to,
        )
        .await?;
        if !blocking.is_empty() {
            return Ok(BomWrite::Overlap(blocking));
        }
        sqlx::query(
            "UPDATE boms SET submitted_at = now(), submitted_by = $2, review_notes = NULL \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::Bom,
            id,
            DocumentAction::Submit,
            None,
            user_id,
        )
        .await?;
        notification::enqueue(
            &mut tx,
            &CreateNotificationJob::new(
                NotificationType::BomPendingApproval,
                NotificationEntity::Bom,
                id,
                Some(user_id),
            ),
        )
        .await?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(detail))
    }

    async fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user_id: Uuid,
        actor: &str,
    ) -> Result<BomWrite<BomDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let item_id: Option<Uuid> = sqlx::query_scalar("SELECT item_id FROM boms WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let Some(item_id) = item_id else {
            return Ok(BomWrite::NotFound);
        };
        lock_output_item(&mut tx, item_id).await?;
        let locked = match lock_draft(&mut tx, id).await? {
            Ok(b) => b,
            Err(w) => return Ok(retype(w)),
        };
        if locked.revision != revision {
            return Ok(BomWrite::Stale);
        }
        let Some(submitted_by) = locked.submitted_by else {
            return Ok(BomWrite::NotSubmitted);
        };
        if user_id == locked.created_by || user_id == submitted_by {
            return Ok(BomWrite::SelfApproval);
        }
        let overlapping: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
            "SELECT id, effective_from FROM boms WHERE item_id = $1 AND status = 'ACTIVE' \
             AND daterange(effective_from, effective_to, '[)') && daterange($2, $3, '[)') \
             ORDER BY id FOR UPDATE",
        )
        .bind(locked.item_id)
        .bind(locked.effective_from)
        .bind(locked.effective_to)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let blocking: Vec<Uuid> = overlapping
            .iter()
            .filter(|(_, from)| *from >= locked.effective_from)
            .map(|(id, _)| *id)
            .collect();
        if !blocking.is_empty() {
            let mut out = Vec::with_capacity(blocking.len());
            for b in blocking {
                out.extend(fetch_record(&mut tx, b).await?);
            }
            return Ok(BomWrite::Overlap(out));
        }
        let trimmed: Vec<Uuid> = overlapping.iter().map(|(id, _)| *id).collect();
        sqlx::query("UPDATE boms SET effective_to = $2 WHERE id = ANY($1)")
            .bind(&trimmed)
            .bind(locked.effective_from)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if let Err(e) = sqlx::query(
            "UPDATE boms SET status = 'ACTIVE', approved_at = now(), approved_by = $2 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)
        {
            return cycle_or(e);
        }
        record_event(
            &mut tx,
            DocumentType::Bom,
            id,
            DocumentAction::Approve,
            None,
            user_id,
        )
        .await?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(detail))
    }

    async fn reject(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<BomWrite<BomDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, id).await? {
            Ok(b) => b,
            Err(w) => return Ok(retype(w)),
        };
        if locked.submitted_by.is_none() {
            return Ok(BomWrite::NotSubmitted);
        }
        sqlx::query(
            "UPDATE boms SET submitted_at = NULL, submitted_by = NULL, review_notes = $2 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::Bom,
            id,
            DocumentAction::Reject,
            Some(&reason),
            user_id,
        )
        .await?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(detail))
    }

    async fn obsolete(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<BomWrite<BomDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_bom(&mut tx, id).await? else {
            return Ok(BomWrite::NotFound);
        };
        if locked.status != BomStatus::Active {
            return Ok(BomWrite::WrongStatus(locked.status));
        }
        sqlx::query(
            "UPDATE boms SET status = 'OBSOLETE', obsoleted_at = now(), obsoleted_by = $2 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        record_event(
            &mut tx,
            DocumentType::Bom,
            id,
            DocumentAction::Obsolete,
            None,
            user_id,
        )
        .await?;
        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(detail))
    }

    async fn copy(
        &self,
        id: Uuid,
        effective_from: NaiveDate,
        user_id: Uuid,
        actor: &str,
    ) -> Result<BomWrite<BomDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let item_id: Option<Uuid> = sqlx::query_scalar("SELECT item_id FROM boms WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let Some(item_id) = item_id else {
            return Ok(BomWrite::NotFound);
        };
        match lock_output_item(&mut tx, item_id).await? {
            Some((_, true, true, _)) => {}
            _ => return Ok(BomWrite::Rejected(vec![BomProblem::ItemNotUsable])),
        }
        let blocking = blocking_active(&mut tx, item_id, effective_from, None).await?;
        if !blocking.is_empty() {
            return Ok(BomWrite::Overlap(blocking));
        }
        let version = next_version(&mut tx, item_id).await?;
        let new_id: Uuid = sqlx::query_scalar(
            "INSERT INTO boms (item_id, production_type, version, output_qty, uom_id, uom_code, \
             uom_name, conversion_factor, yield_rate, effective_from, notes, created_by, \
             process_doc) \
             SELECT item_id, production_type, $2, output_qty, uom_id, uom_code, uom_name, \
             conversion_factor, yield_rate, $3, notes, $4, process_doc FROM boms WHERE id = $1 \
             RETURNING id",
        )
        .bind(id)
        .bind(version)
        .bind(effective_from)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        sqlx::query(
            "INSERT INTO bom_phases (bom_id, seq, code) \
             SELECT $2, seq, code FROM bom_phases WHERE bom_id = $1",
        )
        .bind(id)
        .bind(new_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if let Err(e) = sqlx::query(
            "INSERT INTO bom_lines (bom_id, line_no, phase_id, component_item_id, uom_id, \
             uom_code, uom_name, conversion_factor, qty, scrap_rate, notes) \
             SELECT $2, bl.line_no, np.id, bl.component_item_id, bl.uom_id, bl.uom_code, \
             bl.uom_name, bl.conversion_factor, bl.qty, bl.scrap_rate, bl.notes \
             FROM bom_lines bl \
             LEFT JOIN bom_phases op ON op.id = bl.phase_id \
             LEFT JOIN bom_phases np ON np.bom_id = $2 AND np.code = op.code \
             WHERE bl.bom_id = $1 ORDER BY bl.line_no",
        )
        .bind(id)
        .bind(new_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)
        {
            return cycle_or(e);
        }
        sqlx::query(
            "INSERT INTO bom_steps (bom_id, line_no, section, name, method, kind, min_value, \
             max_value, unit, expected) \
             SELECT $2, line_no, section, name, method, kind, min_value, max_value, unit, \
             expected FROM bom_steps WHERE bom_id = $1",
        )
        .bind(id)
        .bind(new_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let detail = refetch(&mut tx, new_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(BomWrite::Done(detail))
    }
}
