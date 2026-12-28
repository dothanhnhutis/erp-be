use std::{collections::HashMap, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        item::ItemType,
        purchase_order::UserRef,
        stock::{MovementType, StockDocStatus},
        stock_adjustment::{
            AdjustmentReason, StockAdjustmentDetail, StockAdjustmentLineRecord,
            StockAdjustmentRecord,
        },
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock_adjustment::{
            AdjustmentLinePatch, AdjustmentLineRejection, AdjustmentWrite, NewAdjustmentLine,
            NewStockAdjustment, StockAdjustmentFilter, StockAdjustmentPatch, StockAdjustmentRepo,
            StockAdjustmentSort,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{
    BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols,
    ledger::{
        NewMovement, Reversal, Source, check_shortfalls, lock_bins, post_movements, reverse_source,
    },
    user_ref,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::catalog::count,
    repositories::line_order::{LineTable, apply_order},
};

const DOC_TYPE: &str = "SA";
const SOURCE: Source = Source::AdjustmentLine;

#[derive(Clone)]
pub struct PgStockAdjustmentRepo {
    pool: PgPool,
}

impl PgStockAdjustmentRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_ADJUSTMENT: &str = "SELECT sa.id, sa.adjustment_number, sa.adjusted_at, \
     sa.reason_code, sa.reason, sa.notes, sa.status, sa.posted_at, sa.cancelled_at, \
     sa.cancel_reason, sa.created_at, sa.updated_at, \
     (SELECT count(*) FROM stock_adjustment_lines x WHERE x.adjustment_id = sa.id) AS line_count, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM stock_adjustments sa \
     JOIN users cu ON cu.id = sa.created_by \
     LEFT JOIN users pu ON pu.id = sa.posted_by \
     LEFT JOIN users xu ON xu.id = sa.cancelled_by";

static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT sal.id, sal.adjustment_id, sal.line_no, sal.qty_delta_base, sal.notes, \
         sal.created_at, sal.updated_at, {LOT_SUMMARY_COLUMNS}, {ITEM_COLUMNS}, {BIN_COLUMNS} \
         FROM stock_adjustment_lines sal \
         JOIN lots l ON l.id = sal.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = sal.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN storage_bins sb ON sb.id = sal.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE sal.adjustment_id = $1 \
         ORDER BY sal.line_no"
    )
});

const SELECT_LOTS: &str = "SELECT l.id, l.item_id, l.received_at, i.item_type \
     FROM lots l JOIN items i ON i.id = l.item_id WHERE l.id = ANY($1)";
static SELECT_LOTS_LOCKED: LazyLock<String> =
    LazyLock::new(|| format!("{SELECT_LOTS} ORDER BY l.id FOR SHARE OF l"));

#[derive(sqlx::FromRow)]
struct AdjustmentRow {
    id: Uuid,
    adjustment_number: String,
    adjusted_at: DateTime<Utc>,
    reason_code: String,
    reason: Option<String>,
    notes: Option<String>,
    status: String,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    posted_by_id: Option<Uuid>,
    posted_by_username: Option<String>,
    posted_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
}

impl TryFrom<AdjustmentRow> for StockAdjustmentRecord {
    type Error = DomainError;
    fn try_from(r: AdjustmentRow) -> Result<Self, Self::Error> {
        Ok(StockAdjustmentRecord {
            id: r.id,
            adjustment_number: r.adjustment_number,
            adjusted_at: r.adjusted_at,
            reason_code: AdjustmentReason::from_str(&r.reason_code)?,
            reason: r.reason,
            notes: r.notes,
            status: StockDocStatus::from_str(&r.status)?,
            line_count: count(r.line_count),
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            posted_by: user_ref(r.posted_by_id, r.posted_by_username, r.posted_by_email),
            posted_at: r.posted_at,
            cancelled_by: user_ref(
                r.cancelled_by_id,
                r.cancelled_by_username,
                r.cancelled_by_email,
            ),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LineRow {
    id: Uuid,
    adjustment_id: Uuid,
    line_no: i32,
    qty_delta_base: Decimal,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

impl TryFrom<LineRow> for StockAdjustmentLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        Ok(StockAdjustmentLineRecord {
            id: r.id,
            adjustment_id: r.adjustment_id,
            line_no: r.line_no,
            item: r.item.try_into()?,
            lot: r.lot.try_into()?,
            bin: r.bin.try_into()?,
            qty_delta_base: r.qty_delta_base,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &StockAdjustmentFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["sa.adjustment_number", "sa.reason", "sa.notes"],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb)
            .push("sa.status = ")
            .push_bind(status.as_str());
    }
    if let Some(r) = f.reason_code {
        cond.next(qb)
            .push("sa.reason_code = ")
            .push_bind(r.as_str());
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_adjustment_lines x \
                 WHERE x.adjustment_id = sa.id AND x.item_id = ",
            )
            .push_bind(item_id)
            .push(")");
    }
    if let Some(lot_id) = f.lot_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_adjustment_lines x \
                 WHERE x.adjustment_id = sa.id AND x.lot_id = ",
            )
            .push_bind(lot_id)
            .push(")");
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_adjustment_lines x \
                 JOIN storage_bins xb ON xb.id = x.storage_bin_id \
                 JOIN warehouse_zones xz ON xz.id = xb.zone_id \
                 WHERE x.adjustment_id = sa.id AND xz.location_id = ",
            )
            .push_bind(location_id)
            .push(")");
    }
    if let Some(from) = f.date_from {
        cond.next(qb)
            .push("(sa.adjusted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE >= ")
            .push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb)
            .push("(sa.adjusted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE <= ")
            .push_bind(to);
    }
}

fn adjustment_order_by(f: &StockAdjustmentFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            StockAdjustmentSort::AdjustmentNumber => ("sa.adjustment_number", ""),
            StockAdjustmentSort::AdjustedAt => ("sa.adjusted_at", ""),
            StockAdjustmentSort::Status => (
                "CASE sa.status WHEN 'DRAFT' THEN 0 WHEN 'POSTED' THEN 1 ELSE 2 END",
                "",
            ),
            StockAdjustmentSort::CreatedAt => ("sa.created_at", ""),
            StockAdjustmentSort::UpdatedAt => ("sa.updated_at", ""),
        },
        "sa.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<StockAdjustmentDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_ADJUSTMENT);
    qb.push(" WHERE sa.id = ").push_bind(id);
    let row: Option<AdjustmentRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let rows: Vec<LineRow> = sqlx::query_as(SELECT_LINES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(StockAdjustmentDetail {
        adjustment: row.try_into()?,
        lines: rows
            .into_iter()
            .map(StockAdjustmentLineRecord::try_from)
            .collect::<Result<_, _>>()?,
    }))
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<StockAdjustmentDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

struct LockedAdjustment {
    status: StockDocStatus,
    number: String,
    reason_code: AdjustmentReason,
    at: DateTime<Utc>,
}

async fn lock_adjustment(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedAdjustment>, RepoError> {
    let row: Option<(String, String, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT status, adjustment_number, reason_code, adjusted_at FROM stock_adjustments \
         WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|(status, number, reason_code, at)| {
        Ok(LockedAdjustment {
            status: StockDocStatus::from_str(&status)?,
            number,
            reason_code: AdjustmentReason::from_str(&reason_code)?,
            at,
        })
    })
    .transpose()
}

async fn lock_draft(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Result<LockedAdjustment, AdjustmentWrite<()>>, RepoError> {
    Ok(match lock_adjustment(conn, id).await? {
        None => Err(AdjustmentWrite::NotFound),
        Some(a) if a.status != StockDocStatus::Draft => Err(AdjustmentWrite::WrongStatus(a.status)),
        Some(a) => Ok(a),
    })
}

fn retype<T>(w: AdjustmentWrite<()>) -> AdjustmentWrite<T> {
    match w {
        AdjustmentWrite::Done(()) => unreachable!("chỉ đổi kiểu cho kết quả lỗi"),
        AdjustmentWrite::NotFound => AdjustmentWrite::NotFound,
        AdjustmentWrite::LineNotFound => AdjustmentWrite::LineNotFound,
        AdjustmentWrite::LinesChanged => AdjustmentWrite::LinesChanged,
        AdjustmentWrite::WrongStatus(s) => AdjustmentWrite::WrongStatus(s),
        AdjustmentWrite::LinesRejected(r) => AdjustmentWrite::LinesRejected(r),
        AdjustmentWrite::NoLines => AdjustmentWrite::NoLines,
        AdjustmentWrite::Shortfall(s) => AdjustmentWrite::Shortfall(s),
        AdjustmentWrite::BinsCounting(b) => AdjustmentWrite::BinsCounting(b),
    }
}

#[derive(Debug, Clone, Copy, sqlx::FromRow)]
struct LineInput {
    line_no: i32,
    lot_id: Uuid,
    storage_bin_id: Uuid,
    qty_delta_base: Decimal,
}

struct LineChecks {
    rejected: Vec<(i32, AdjustmentLineRejection)>,
    lot_items: HashMap<Uuid, Uuid>,
}

async fn check_lines(
    conn: &mut PgConnection,
    reason: AdjustmentReason,
    lines: &[LineInput],
    posting: Option<DateTime<Utc>>,
) -> Result<LineChecks, RepoError> {
    use AdjustmentLineRejection::*;
    let bin_ids: Vec<Uuid> = lines.iter().map(|l| l.storage_bin_id).collect();
    let bins = lock_bins(conn, &bin_ids).await?;
    let mut lot_ids: Vec<Uuid> = lines.iter().map(|l| l.lot_id).collect();
    lot_ids.sort_unstable();
    lot_ids.dedup();
    let sql = if posting.is_some() {
        SELECT_LOTS_LOCKED.as_str()
    } else {
        SELECT_LOTS
    };
    let rows: Vec<(Uuid, Uuid, DateTime<Utc>, String)> = sqlx::query_as(sql)
        .bind(&lot_ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let lots: HashMap<Uuid, (Uuid, DateTime<Utc>, ItemType)> = rows
        .into_iter()
        .map(|(id, item_id, received_at, item_type)| {
            Ok((id, (item_id, received_at, ItemType::from_str(&item_type)?)))
        })
        .collect::<Result<_, DomainError>>()?;

    let mut rejected = Vec::new();
    for line in lines {
        let Some((_, received_at, item_type)) = lots.get(&line.lot_id) else {
            rejected.push((line.line_no, LotNotFound));
            continue;
        };
        let Some(bin) = bins.get(&line.storage_bin_id) else {
            rejected.push((line.line_no, BinNotFound));
            continue;
        };
        let increases = line.qty_delta_base > Decimal::ZERO;
        let problem = if !reason.allows(line.qty_delta_base) {
            Some(WrongDirection(reason))
        } else if increases && !bin.usable {
            Some(BinInactive)
        } else if increases && bin.zone_type != item_type.zone_type() {
            Some(BinZoneMismatch)
        } else if posting.is_some() && bin.counting {
            Some(BinCounting)
        } else {
            posting
                .filter(|at| at < received_at)
                .map(|_| BeforeLotReceived)
        };
        rejected.extend(problem.map(|p| (line.line_no, p)));
    }
    Ok(LineChecks {
        rejected,
        lot_items: lots
            .into_iter()
            .map(|(id, (item, _, _))| (id, item))
            .collect(),
    })
}

async fn insert_line(
    conn: &mut PgConnection,
    adjustment_id: Uuid,
    line_no: i32,
    item_id: Uuid,
    line: &NewAdjustmentLine,
) -> Result<(), RepoError> {
    sqlx::query(
        "INSERT INTO stock_adjustment_lines (adjustment_id, line_no, item_id, lot_id, \
         storage_bin_id, qty_delta_base, notes) VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(adjustment_id)
    .bind(line_no)
    .bind(item_id)
    .bind(line.lot_id)
    .bind(line.storage_bin_id)
    .bind(line.qty_delta_base)
    .bind(line.notes.as_deref())
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn current_lines(conn: &mut PgConnection, id: Uuid) -> Result<Vec<PostLine>, RepoError> {
    sqlx::query_as(
        "SELECT id, line_no, lot_id, storage_bin_id, qty_delta_base \
         FROM stock_adjustment_lines WHERE adjustment_id = $1 ORDER BY line_no",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

#[derive(sqlx::FromRow)]
struct PostLine {
    id: Uuid,
    #[sqlx(flatten)]
    input: LineInput,
}

impl StockAdjustmentRepo for PgStockAdjustmentRepo {
    async fn list(
        &self,
        filter: &StockAdjustmentFilter,
        page: PageRequest,
    ) -> Result<Paged<StockAdjustmentRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM stock_adjustments sa");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_ADJUSTMENT);
        push_filters(&mut rows, filter);
        rows.push(adjustment_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<AdjustmentRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(StockAdjustmentRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<StockAdjustmentDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        adjustment: NewStockAdjustment,
        actor: &str,
    ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let inputs: Vec<LineInput> = (1..)
            .zip(&adjustment.lines)
            .map(|(line_no, l)| LineInput {
                line_no,
                lot_id: l.lot_id,
                storage_bin_id: l.storage_bin_id,
                qty_delta_base: l.qty_delta_base,
            })
            .collect();
        let checks = check_lines(&mut tx, adjustment.reason_code, &inputs, None).await?;
        if !checks.rejected.is_empty() {
            return Ok(AdjustmentWrite::LinesRejected(checks.rejected));
        }

        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_adjustments (adjustment_number, adjusted_at, reason_code, reason, \
             notes, created_by) VALUES ($1, COALESCE($2, now()), $3, $4, $5, $6) RETURNING id",
        )
        .bind(&number)
        .bind(adjustment.adjusted_at)
        .bind(adjustment.reason_code.as_str())
        .bind(adjustment.reason.as_deref())
        .bind(adjustment.notes.as_deref())
        .bind(adjustment.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        for (line_no, line) in (1..).zip(&adjustment.lines) {
            insert_line(&mut tx, id, line_no, checks.lot_items[&line.lot_id], line).await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: StockAdjustmentPatch,
        actor: &str,
    ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        if let Some(reason) = patch.reason_code.filter(|r| *r != locked.reason_code) {
            let bad: Vec<(i32, AdjustmentLineRejection)> = current_lines(&mut tx, id)
                .await?
                .into_iter()
                .filter(|l| !reason.allows(l.input.qty_delta_base))
                .map(|l| {
                    (
                        l.input.line_no,
                        AdjustmentLineRejection::WrongDirection(reason),
                    )
                })
                .collect();
            if !bad.is_empty() {
                return Ok(AdjustmentWrite::LinesRejected(bad));
            }
        }
        sqlx::query(
            "UPDATE stock_adjustments SET adjusted_at = COALESCE($2, adjusted_at), \
             reason_code = COALESCE($3, reason_code), \
             reason = CASE WHEN $4 THEN $5 ELSE reason END, \
             notes = CASE WHEN $6 THEN $7 ELSE notes END WHERE id = $1",
        )
        .bind(id)
        .bind(patch.adjusted_at)
        .bind(patch.reason_code.map(AdjustmentReason::as_str))
        .bind(patch.reason.is_some())
        .bind(patch.reason.as_ref().and_then(|v| v.as_deref()))
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|v| v.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<AdjustmentWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, id).await? {
            return Ok(w);
        }
        for sql in [
            "DELETE FROM stock_adjustment_lines WHERE adjustment_id = $1",
            "DELETE FROM stock_adjustments WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(()))
    }

    async fn add_line(
        &self,
        adjustment_id: Uuid,
        line: NewAdjustmentLine,
        actor: &str,
    ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, adjustment_id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let line_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(line_no), 0) + 1 FROM stock_adjustment_lines \
             WHERE adjustment_id = $1",
        )
        .bind(adjustment_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let input = LineInput {
            line_no,
            lot_id: line.lot_id,
            storage_bin_id: line.storage_bin_id,
            qty_delta_base: line.qty_delta_base,
        };
        let checks = check_lines(&mut tx, locked.reason_code, &[input], None).await?;
        if !checks.rejected.is_empty() {
            return Ok(AdjustmentWrite::LinesRejected(checks.rejected));
        }
        let item_id = checks.lot_items[&line.lot_id];
        insert_line(&mut tx, adjustment_id, line_no, item_id, &line).await?;

        let detail = refetch(&mut tx, adjustment_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(detail))
    }

    async fn update_line(
        &self,
        adjustment_id: Uuid,
        line_id: Uuid,
        patch: AdjustmentLinePatch,
        actor: &str,
    ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, adjustment_id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let current: Option<LineInput> = sqlx::query_as(
            "SELECT line_no, lot_id, storage_bin_id, qty_delta_base \
             FROM stock_adjustment_lines WHERE id = $2 AND adjustment_id = $1",
        )
        .bind(adjustment_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some(mut input) = current else {
            return Ok(AdjustmentWrite::LineNotFound);
        };
        if let Some(q) = patch.qty_delta_base {
            input.qty_delta_base = q;
            let checks = check_lines(&mut tx, locked.reason_code, &[input], None).await?;
            if !checks.rejected.is_empty() {
                return Ok(AdjustmentWrite::LinesRejected(checks.rejected));
            }
        }
        sqlx::query(
            "UPDATE stock_adjustment_lines \
             SET qty_delta_base = COALESCE($3, qty_delta_base), \
                 notes = CASE WHEN $4 THEN $5 ELSE notes END \
             WHERE id = $2 AND adjustment_id = $1",
        )
        .bind(adjustment_id)
        .bind(line_id)
        .bind(patch.qty_delta_base)
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, adjustment_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(detail))
    }

    async fn delete_line(
        &self,
        adjustment_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<AdjustmentWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, adjustment_id).await? {
            return Ok(w);
        }
        let deleted =
            sqlx::query("DELETE FROM stock_adjustment_lines WHERE id = $2 AND adjustment_id = $1")
                .bind(adjustment_id)
                .bind(line_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
        if deleted == 0 {
            return Ok(AdjustmentWrite::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(()))
    }

    async fn reorder_lines(
        &self,
        adjustment_id: Uuid,
        line_ids: Vec<Uuid>,
        actor: &str,
    ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, adjustment_id).await? {
            return Ok(retype(w));
        }
        let table = LineTable {
            table: "stock_adjustment_lines",
            parent: "adjustment_id",
        };
        if !apply_order(&mut tx, table, adjustment_id, &line_ids).await? {
            return Ok(AdjustmentWrite::LinesChanged);
        }

        let detail = refetch(&mut tx, adjustment_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(detail))
    }

    async fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let lines = current_lines(&mut tx, id).await?;
        if lines.is_empty() {
            return Ok(AdjustmentWrite::NoLines);
        }
        let inputs: Vec<LineInput> = lines.iter().map(|l| l.input).collect();
        let checks = check_lines(&mut tx, locked.reason_code, &inputs, Some(locked.at)).await?;
        if !checks.rejected.is_empty() {
            return Ok(AdjustmentWrite::LinesRejected(checks.rejected));
        }

        let mut delta: HashMap<(Uuid, Uuid), Decimal> = HashMap::new();
        for l in &inputs {
            *delta.entry((l.lot_id, l.storage_bin_id)).or_default() += l.qty_delta_base;
        }
        let short = check_shortfalls(&mut tx, &delta).await?;
        if !short.is_empty() {
            return Ok(AdjustmentWrite::Shortfall(short));
        }

        let mut moves: Vec<NewMovement> = lines
            .iter()
            .map(|l| NewMovement {
                movement_type: MovementType::Adjustment,
                lot_id: l.input.lot_id,
                bin_id: l.input.storage_bin_id,
                qty_base: l.input.qty_delta_base,
                source_line_id: l.id,
            })
            .collect();
        moves.sort_by_key(|m| m.qty_base < Decimal::ZERO);
        post_movements(&mut tx, SOURCE, locked.at, user_id, &moves).await?;
        sqlx::query(
            "UPDATE stock_adjustments SET status = 'POSTED', posted_by = $2, posted_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<AdjustmentWrite<StockAdjustmentDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_adjustment(&mut tx, id).await? else {
            return Ok(AdjustmentWrite::NotFound);
        };
        if locked.status != StockDocStatus::Posted {
            return Ok(AdjustmentWrite::WrongStatus(locked.status));
        }
        let notes = format!("Huỷ phiếu {}", locked.number);
        match reverse_source(&mut tx, SOURCE, id, user_id, &notes).await? {
            Reversal::Done(_) => {}
            Reversal::BinsCounting(bins) => return Ok(AdjustmentWrite::BinsCounting(bins)),
            Reversal::Shortfall(short) => return Ok(AdjustmentWrite::Shortfall(short)),
        }
        sqlx::query(
            "UPDATE stock_adjustments SET status = 'CANCELLED', cancelled_by = $2, \
             cancelled_at = now(), cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(AdjustmentWrite::Done(detail))
    }
}
