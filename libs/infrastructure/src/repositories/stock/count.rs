use std::{collections::HashMap, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        purchase_order::UserRef,
        stock::MovementType,
        stock_count::{
            CountStatus, StockCountDetail, StockCountLineRecord, StockCountRecord, StockCountScan,
        },
        warehouse::ParentRef,
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock_count::{
            CountLinePatch, CountLineRejection, CountScanRejection, CountScope,
            CountScopeRejection, CountWrite, NewCountLine, NewCountScan, NewStockCount,
            StockCountFilter, StockCountPatch, StockCountRepo, StockCountSort,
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

use super::{
    BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols,
    ledger::{NewMovement, Reversal, Source, check_shortfalls, post_movements, reverse_source},
    user_ref,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::{catalog::count, notification},
};

const DOC_TYPE: &str = "SC";
const SOURCE: Source = Source::CountLine;

#[derive(Clone)]
pub struct PgStockCountRepo {
    pool: PgPool,
}

impl PgStockCountRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const SELECT_COUNT: &str = "SELECT sc.id, sc.count_number, sc.status, sc.started_at, sc.notes, \
     sc.posted_at, sc.cancelled_at, sc.cancel_reason, sc.created_at, sc.updated_at, \
     (SELECT count(*) FROM stock_count_lines x WHERE x.count_id = sc.id) AS line_count, \
     (SELECT count(*) FROM stock_count_lines x \
      WHERE x.count_id = sc.id AND x.counted_qty_base IS NOT NULL) AS counted_line_count, \
     lo.id AS location_id, lo.code AS location_code, lo.name AS location_name, \
     lo.is_active AS location_is_active, \
     z.id AS zone_id, z.code AS zone_code, z.name AS zone_name, z.is_active AS zone_is_active, \
     sb.id AS bin_id, sb.code AS bin_code, sb.name AS bin_name, sb.is_active AS bin_is_active, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     su.id AS started_by_id, su.username AS started_by_username, su.email AS started_by_email, \
     pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM stock_counts sc \
     JOIN locations lo ON lo.id = sc.location_id \
     LEFT JOIN warehouse_zones z ON z.id = sc.zone_id \
     LEFT JOIN storage_bins sb ON sb.id = sc.storage_bin_id \
     JOIN users cu ON cu.id = sc.created_by \
     LEFT JOIN users su ON su.id = sc.started_by \
     LEFT JOIN users pu ON pu.id = sc.posted_by \
     LEFT JOIN users xu ON xu.id = sc.cancelled_by";

static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT scl.id, scl.count_id, scl.line_no, scl.revision, scl.system_qty_base, scl.counted_qty_base, \
         scl.diff_qty_base, scl.counted_at, scl.notes, scl.created_at, scl.updated_at, \
         ku.id AS counted_by_id, ku.username AS counted_by_username, \
         ku.email AS counted_by_email, \
         {LOT_SUMMARY_COLUMNS}, {ITEM_COLUMNS}, {BIN_COLUMNS} \
         FROM stock_count_lines scl \
         JOIN lots l ON l.id = scl.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = scl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN storage_bins sb ON sb.id = scl.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         LEFT JOIN users ku ON ku.id = scl.counted_by \
         WHERE scl.count_id = $1 \
         ORDER BY scl.line_no"
    )
});

const CHECK_SCOPE: &str = r#"
    SELECT EXISTS (SELECT 1 FROM locations WHERE id = $1),
           $2::UUID IS NULL OR EXISTS (SELECT 1 FROM warehouse_zones WHERE id = $2 AND location_id = $1),
           $3::UUID IS NULL OR EXISTS (SELECT 1 FROM storage_bins WHERE id = $3 AND zone_id = $2)
"#;

const LOCK_SCOPE_BINS: &str = r#"
    SELECT sb.id FROM storage_bins sb JOIN warehouse_zones z ON z.id = sb.zone_id
    WHERE z.location_id = $1 AND ($2::UUID IS NULL OR z.id = $2)
      AND ($3::UUID IS NULL OR sb.id = $3)
    ORDER BY sb.id
    FOR UPDATE OF sb
"#;

const OVERLAPPING_BINS: &str = r#"
    SELECT lo.code || '/' || z.code || '/' || sb.code AS path
    FROM storage_bins sb JOIN warehouse_zones z ON z.id = sb.zone_id
    JOIN locations lo ON lo.id = z.location_id
    WHERE sb.id = ANY($1) AND EXISTS (
        SELECT 1 FROM stock_counts sc
        WHERE sc.status = 'COUNTING' AND sc.id <> $2 AND sc.location_id = z.location_id
          AND (sc.zone_id IS NULL OR sc.zone_id = z.id)
          AND (sc.storage_bin_id IS NULL OR sc.storage_bin_id = sb.id))
    ORDER BY path
"#;

const SNAPSHOT_LINES: &str = r#"
    INSERT INTO stock_count_lines (count_id, line_no, item_id, lot_id, storage_bin_id,
                                   system_qty_base)
    SELECT $1, row_number() OVER (ORDER BY lo.code, z.code, sb.code, i.code, l.lot_code),
           sbal.item_id, sbal.lot_id, sbal.storage_bin_id, sbal.qty_base
    FROM stock_balances sbal
    JOIN lots l ON l.id = sbal.lot_id
    JOIN items i ON i.id = sbal.item_id
    JOIN storage_bins sb ON sb.id = sbal.storage_bin_id
    JOIN warehouse_zones z ON z.id = sb.zone_id
    JOIN locations lo ON lo.id = z.location_id
    WHERE sbal.storage_bin_id = ANY($2) AND sbal.qty_base > 0
"#;

#[derive(sqlx::FromRow)]
struct CountRow {
    id: Uuid,
    count_number: String,
    status: String,
    started_at: Option<DateTime<Utc>>,
    notes: Option<String>,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    counted_line_count: i64,
    location_id: Uuid,
    location_code: String,
    location_name: String,
    location_is_active: bool,
    zone_id: Option<Uuid>,
    zone_code: Option<String>,
    zone_name: Option<String>,
    zone_is_active: Option<bool>,
    bin_id: Option<Uuid>,
    bin_code: Option<String>,
    bin_name: Option<String>,
    bin_is_active: Option<bool>,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    started_by_id: Option<Uuid>,
    started_by_username: Option<String>,
    started_by_email: Option<String>,
    posted_by_id: Option<Uuid>,
    posted_by_username: Option<String>,
    posted_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
}

fn parent_ref(
    id: Option<Uuid>,
    code: Option<String>,
    name: Option<String>,
    is_active: Option<bool>,
) -> Option<ParentRef> {
    match (id, code, name, is_active) {
        (Some(id), Some(code), Some(name), Some(is_active)) => Some(ParentRef {
            id,
            code,
            name,
            is_active,
        }),
        _ => None,
    }
}

impl TryFrom<CountRow> for StockCountRecord {
    type Error = DomainError;
    fn try_from(r: CountRow) -> Result<Self, Self::Error> {
        Ok(StockCountRecord {
            id: r.id,
            count_number: r.count_number,
            location: ParentRef {
                id: r.location_id,
                code: r.location_code,
                name: r.location_name,
                is_active: r.location_is_active,
            },
            zone: parent_ref(r.zone_id, r.zone_code, r.zone_name, r.zone_is_active),
            bin: parent_ref(r.bin_id, r.bin_code, r.bin_name, r.bin_is_active),
            status: CountStatus::from_str(&r.status)?,
            started_at: r.started_at,
            started_by: user_ref(r.started_by_id, r.started_by_username, r.started_by_email),
            notes: r.notes,
            line_count: count(r.line_count),
            counted_line_count: count(r.counted_line_count),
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
    count_id: Uuid,
    line_no: i32,
    revision: i32,
    system_qty_base: Decimal,
    counted_qty_base: Option<Decimal>,
    diff_qty_base: Option<Decimal>,
    counted_at: Option<DateTime<Utc>>,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    counted_by_id: Option<Uuid>,
    counted_by_username: Option<String>,
    counted_by_email: Option<String>,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

impl TryFrom<LineRow> for StockCountLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        Ok(StockCountLineRecord {
            id: r.id,
            count_id: r.count_id,
            line_no: r.line_no,
            revision: r.revision,
            item: r.item.try_into()?,
            lot: r.lot.try_into()?,
            bin: r.bin.try_into()?,
            system_qty_base: r.system_qty_base,
            counted_qty_base: r.counted_qty_base,
            diff_qty_base: r.diff_qty_base,
            counted_at: r.counted_at,
            counted_by: user_ref(r.counted_by_id, r.counted_by_username, r.counted_by_email),
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &StockCountFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["sc.count_number", "sc.notes"], q);
    }
    if let Some(status) = f.status {
        cond.next(qb)
            .push("sc.status = ")
            .push_bind(status.as_str());
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push("sc.location_id = ")
            .push_bind(location_id);
    }
    if let Some(zone_id) = f.zone_id {
        cond.next(qb).push("sc.zone_id = ").push_bind(zone_id);
    }
    const DAY: &str =
        "(COALESCE(sc.started_at, sc.created_at) AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE";
    if let Some(from) = f.date_from {
        cond.next(qb).push(DAY).push(" >= ").push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb).push(DAY).push(" <= ").push_bind(to);
    }
}

fn count_order_by(f: &StockCountFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            StockCountSort::CountNumber => ("sc.count_number", ""),
            StockCountSort::Status => (
                "CASE sc.status WHEN 'DRAFT' THEN 0 WHEN 'COUNTING' THEN 1 \
                 WHEN 'POSTED' THEN 2 ELSE 3 END",
                "",
            ),
            StockCountSort::StartedAt => ("sc.started_at", " NULLS LAST"),
            StockCountSort::CreatedAt => ("sc.created_at", ""),
            StockCountSort::UpdatedAt => ("sc.updated_at", ""),
        },
        "sc.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<StockCountDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_COUNT);
    qb.push(" WHERE sc.id = ").push_bind(id);
    let row: Option<CountRow> = qb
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
    Ok(Some(StockCountDetail {
        count: row.try_into()?,
        lines: rows
            .into_iter()
            .map(StockCountLineRecord::try_from)
            .collect::<Result<_, _>>()?,
    }))
}

async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<StockCountDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

struct LockedCount {
    status: CountStatus,
    number: String,
    scope: CountScope,
}

type CountHeaderRow = (String, String, Uuid, Option<Uuid>, Option<Uuid>);

async fn lock_count(conn: &mut PgConnection, id: Uuid) -> Result<Option<LockedCount>, RepoError> {
    let row: Option<CountHeaderRow> = sqlx::query_as(
        "SELECT status, count_number, location_id, zone_id, storage_bin_id FROM stock_counts \
         WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|(status, number, location_id, zone_id, storage_bin_id)| {
        Ok(LockedCount {
            status: CountStatus::from_str(&status)?,
            number,
            scope: CountScope {
                location_id,
                zone_id,
                storage_bin_id,
            },
        })
    })
    .transpose()
}

async fn lock_in(
    conn: &mut PgConnection,
    id: Uuid,
    want: CountStatus,
) -> Result<Result<LockedCount, CountWrite<()>>, RepoError> {
    Ok(match lock_count(conn, id).await? {
        None => Err(CountWrite::NotFound),
        Some(c) if c.status != want => Err(CountWrite::WrongStatus(c.status)),
        Some(c) => Ok(c),
    })
}

fn retype<T>(w: CountWrite<()>) -> CountWrite<T> {
    match w {
        CountWrite::Done(()) => unreachable!("chỉ đổi kiểu cho kết quả lỗi"),
        CountWrite::NotFound => CountWrite::NotFound,
        CountWrite::LineNotFound => CountWrite::LineNotFound,
        CountWrite::WrongStatus(s) => CountWrite::WrongStatus(s),
        CountWrite::Stale => CountWrite::Stale,
        CountWrite::ScopeRejected(r) => CountWrite::ScopeRejected(r),
        CountWrite::LineRejected(r) => CountWrite::LineRejected(r),
        CountWrite::ScanRejected(r) => CountWrite::ScanRejected(r),
        CountWrite::NoBins => CountWrite::NoBins,
        CountWrite::BinsCounting(b) => CountWrite::BinsCounting(b),
        CountWrite::Uncounted(n) => CountWrite::Uncounted(n),
        CountWrite::Shortfall(s) => CountWrite::Shortfall(s),
    }
}

async fn check_scope(
    conn: &mut PgConnection,
    scope: CountScope,
) -> Result<Option<CountScopeRejection>, RepoError> {
    let (location, zone, bin): (bool, bool, bool) = sqlx::query_as(CHECK_SCOPE)
        .bind(scope.location_id)
        .bind(scope.zone_id)
        .bind(scope.storage_bin_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(if !location {
        Some(CountScopeRejection::LocationNotFound)
    } else if !zone {
        Some(CountScopeRejection::ZoneNotInLocation)
    } else if !bin {
        Some(CountScopeRejection::BinNotInZone)
    } else {
        None
    })
}

async fn uncounted(conn: &mut PgConnection, id: Uuid) -> Result<i64, RepoError> {
    sqlx::query_scalar(
        "SELECT count(*) FROM stock_count_lines WHERE count_id = $1 \
         AND counted_qty_base IS NULL",
    )
    .bind(id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

struct FreePackage {
    id: Uuid,
    code: String,
    lot_id: Uuid,
    qty_base: Decimal,
}

async fn free_package(
    conn: &mut PgConnection,
    count_id: Uuid,
    code: &str,
) -> Result<Result<FreePackage, CountScanRejection>, RepoError> {
    let row: Option<(Uuid, String, Uuid, Decimal, bool)> = sqlx::query_as(
        "SELECT id, package_code, lot_id, qty_base, status = 'VOID' FROM packages \
         WHERE package_code = $1 FOR SHARE",
    )
    .bind(code)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some((id, code, lot_id, qty_base, void)) = row else {
        return Ok(Err(CountScanRejection::PackageNotFound));
    };
    if void {
        return Ok(Err(CountScanRejection::PackageVoid));
    }
    let scanned: Option<(String, i32)> = sqlx::query_as(
        "SELECT COALESCE(u.username, u.email), l.line_no FROM stock_count_packages cp \
         JOIN users u ON u.id = cp.scanned_by \
         JOIN stock_count_lines l ON l.id = cp.count_line_id \
         WHERE cp.count_id = $1 AND cp.package_id = $2",
    )
    .bind(count_id)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(match scanned {
        Some((by, line_no)) => Err(CountScanRejection::AlreadyScanned { by, line_no }),
        None => Ok(FreePackage {
            id,
            code,
            lot_id,
            qty_base,
        }),
    })
}

async fn record_package(
    conn: &mut PgConnection,
    count_id: Uuid,
    line_id: Uuid,
    package: &FreePackage,
    user_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query(
        "INSERT INTO stock_count_packages (count_id, count_line_id, package_id, qty_base, \
         scanned_by) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(count_id)
    .bind(line_id)
    .bind(package.id)
    .bind(package.qty_base)
    .bind(user_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn notify_counted(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    user_id: Uuid,
) -> Result<(), RepoError> {
    notification::enqueue(
        tx,
        &CreateNotificationJob::new(
            NotificationType::StockCountCounted,
            NotificationEntity::StockCount,
            id,
            Some(user_id),
        ),
    )
    .await
}

impl StockCountRepo for PgStockCountRepo {
    async fn list(
        &self,
        filter: &StockCountFilter,
        page: PageRequest,
    ) -> Result<Paged<StockCountRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM stock_counts sc");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_COUNT);
        push_filters(&mut rows, filter);
        rows.push(count_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<CountRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(StockCountRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<StockCountDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        new: NewStockCount,
        actor: &str,
    ) -> Result<CountWrite<StockCountDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Some(r) = check_scope(&mut tx, new.scope).await? {
            return Ok(CountWrite::ScopeRejected(r));
        }
        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_counts (count_number, location_id, zone_id, storage_bin_id, \
             notes, created_by) VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        )
        .bind(&number)
        .bind(new.scope.location_id)
        .bind(new.scope.zone_id)
        .bind(new.scope.storage_bin_id)
        .bind(new.notes.as_deref())
        .bind(new.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: StockCountPatch,
        actor: &str,
    ) -> Result<CountWrite<StockCountDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_in(&mut tx, id, CountStatus::Draft).await? {
            return Ok(retype(w));
        }
        if let Some(scope) = patch.scope
            && let Some(r) = check_scope(&mut tx, scope).await?
        {
            return Ok(CountWrite::ScopeRejected(r));
        }
        sqlx::query(
            "UPDATE stock_counts SET \
             location_id = CASE WHEN $2 THEN $3 ELSE location_id END, \
             zone_id = CASE WHEN $2 THEN $4 ELSE zone_id END, \
             storage_bin_id = CASE WHEN $2 THEN $5 ELSE storage_bin_id END, \
             notes = CASE WHEN $6 THEN $7 ELSE notes END WHERE id = $1",
        )
        .bind(id)
        .bind(patch.scope.is_some())
        .bind(patch.scope.map(|s| s.location_id))
        .bind(patch.scope.and_then(|s| s.zone_id))
        .bind(patch.scope.and_then(|s| s.storage_bin_id))
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|v| v.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<CountWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_in(&mut tx, id, CountStatus::Draft).await? {
            return Ok(w);
        }
        sqlx::query("DELETE FROM stock_counts WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(()))
    }

    async fn start(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<CountWrite<StockCountDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_in(&mut tx, id, CountStatus::Draft).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let bins: Vec<Uuid> = sqlx::query_scalar(LOCK_SCOPE_BINS)
            .bind(locked.scope.location_id)
            .bind(locked.scope.zone_id)
            .bind(locked.scope.storage_bin_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if bins.is_empty() {
            return Ok(CountWrite::NoBins);
        }
        let overlapping: Vec<String> = sqlx::query_scalar(OVERLAPPING_BINS)
            .bind(&bins)
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if !overlapping.is_empty() {
            return Ok(CountWrite::BinsCounting(overlapping));
        }
        sqlx::query(SNAPSHOT_LINES)
            .bind(id)
            .bind(&bins)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(
            "UPDATE stock_counts SET status = 'COUNTING', started_at = now(), started_by = $2 \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(detail))
    }

    async fn update_line(
        &self,
        id: Uuid,
        line_id: Uuid,
        revision: i32,
        patch: CountLinePatch,
        user_id: Uuid,
        actor: &str,
    ) -> Result<CountWrite<StockCountDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_in(&mut tx, id, CountStatus::Counting).await? {
            return Ok(retype(w));
        }
        let current: Option<(bool, i32)> = sqlx::query_as(
            "SELECT counted_qty_base IS NOT NULL, revision FROM stock_count_lines \
             WHERE id = $2 AND count_id = $1",
        )
        .bind(id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((was_counted, current_revision)) = current else {
            return Ok(CountWrite::LineNotFound);
        };
        if current_revision != revision {
            return Ok(CountWrite::Stale);
        }
        sqlx::query(
            "UPDATE stock_count_lines \
             SET counted_qty_base = COALESCE($3, counted_qty_base), \
                 counted_at = CASE WHEN $3 IS NULL THEN counted_at ELSE now() END, \
                 counted_by = CASE WHEN $3 IS NULL THEN counted_by ELSE $4 END, \
                 notes = CASE WHEN $5 THEN $6 ELSE notes END \
             WHERE id = $2 AND count_id = $1",
        )
        .bind(id)
        .bind(line_id)
        .bind(patch.counted_qty_base)
        .bind(user_id)
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if patch.counted_qty_base.is_some_and(|q| q.is_zero()) {
            sqlx::query("DELETE FROM stock_count_packages WHERE count_line_id = $1")
                .bind(line_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        if !was_counted && patch.counted_qty_base.is_some() && uncounted(&mut tx, id).await? == 0 {
            notify_counted(&mut tx, id, user_id).await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(detail))
    }

    async fn add_line(
        &self,
        id: Uuid,
        line: NewCountLine,
        user_id: Uuid,
        actor: &str,
    ) -> Result<CountWrite<StockCountDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_in(&mut tx, id, CountStatus::Counting).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let lot_item: Option<Uuid> = sqlx::query_scalar("SELECT item_id FROM lots WHERE id = $1")
            .bind(line.lot_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let Some(item_id) = lot_item else {
            return Ok(CountWrite::LineRejected(CountLineRejection::LotNotFound));
        };
        let bin: Option<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT z.location_id, z.id FROM storage_bins sb \
             JOIN warehouse_zones z ON z.id = sb.zone_id WHERE sb.id = $1",
        )
        .bind(line.storage_bin_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((location_id, zone_id)) = bin else {
            return Ok(CountWrite::LineRejected(CountLineRejection::BinNotFound));
        };
        let s = locked.scope;
        let in_scope = location_id == s.location_id
            && s.zone_id.is_none_or(|z| z == zone_id)
            && s.storage_bin_id.is_none_or(|b| b == line.storage_bin_id);
        if !in_scope {
            return Ok(CountWrite::LineRejected(CountLineRejection::BinOutOfScope));
        }
        let existing: Option<i32> = sqlx::query_scalar(
            "SELECT line_no FROM stock_count_lines \
             WHERE count_id = $1 AND lot_id = $2 AND storage_bin_id = $3",
        )
        .bind(id)
        .bind(line.lot_id)
        .bind(line.storage_bin_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if let Some(no) = existing {
            return Ok(CountWrite::LineRejected(CountLineRejection::Duplicate(no)));
        }
        let package = match &line.package_code {
            None => None,
            Some(code) => match free_package(&mut tx, id, code).await? {
                Ok(p) if p.lot_id != line.lot_id => {
                    return Ok(CountWrite::ScanRejected(
                        CountScanRejection::PackageOtherLot,
                    ));
                }
                Ok(p) => Some(p),
                Err(r) => return Ok(CountWrite::ScanRejected(r)),
            },
        };
        let (line_count, open): (i64, i64) = sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE counted_qty_base IS NULL) \
             FROM stock_count_lines WHERE count_id = $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let line_id: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_count_lines (count_id, line_no, item_id, lot_id, storage_bin_id, \
             system_qty_base, counted_qty_base, counted_at, counted_by, notes) \
             SELECT $1, COALESCE((SELECT max(line_no) FROM stock_count_lines \
                                  WHERE count_id = $1), 0) + 1, \
                    $2, $3, $4, \
                    COALESCE((SELECT qty_base FROM stock_balances \
                              WHERE lot_id = $3 AND storage_bin_id = $4), 0), \
                    $5, now(), $6, $7 RETURNING id",
        )
        .bind(id)
        .bind(item_id)
        .bind(line.lot_id)
        .bind(line.storage_bin_id)
        .bind(line.counted_qty_base)
        .bind(user_id)
        .bind(line.notes.as_deref())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if let Some(package) = &package {
            record_package(&mut tx, id, line_id, package, user_id).await?;
        }
        if line_count == 0 && open == 0 {
            notify_counted(&mut tx, id, user_id).await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(detail))
    }

    async fn scan_package(
        &self,
        id: Uuid,
        scan: NewCountScan,
        user_id: Uuid,
        actor: &str,
    ) -> Result<CountWrite<StockCountScan>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_in(&mut tx, id, CountStatus::Counting).await? {
            return Ok(retype(w));
        }
        let package = match free_package(&mut tx, id, &scan.package_code).await? {
            Ok(p) => p,
            Err(r) => return Ok(CountWrite::ScanRejected(r)),
        };
        let lines: Vec<(Uuid, i32, bool)> = sqlx::query_as(
            "SELECT id, line_no, counted_qty_base IS NOT NULL FROM stock_count_lines \
             WHERE count_id = $1 AND lot_id = $2 \
             AND ($3::UUID IS NULL OR storage_bin_id = $3) ORDER BY line_no",
        )
        .bind(id)
        .bind(package.lot_id)
        .bind(scan.storage_bin_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let (line_id, line_no, was_counted) = match lines[..] {
            [] => return Ok(CountWrite::ScanRejected(CountScanRejection::LotNotListed)),
            [line] => line,
            _ => {
                return Ok(CountWrite::ScanRejected(CountScanRejection::ManyBins(
                    lines.len() as u64,
                )));
            }
        };
        record_package(&mut tx, id, line_id, &package, user_id).await?;
        let counted_qty_base: Decimal = sqlx::query_scalar(
            "UPDATE stock_count_lines \
             SET counted_qty_base = COALESCE(counted_qty_base, 0) + $2, counted_at = now(), \
                 counted_by = $3 WHERE id = $1 RETURNING counted_qty_base",
        )
        .bind(line_id)
        .bind(package.qty_base)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if !was_counted && uncounted(&mut tx, id).await? == 0 {
            notify_counted(&mut tx, id, user_id).await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(StockCountScan {
            detail,
            line_id,
            line_no,
            package_code: package.code,
            qty_base: package.qty_base,
            counted_qty_base,
        }))
    }

    async fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<CountWrite<StockCountDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_in(&mut tx, id, CountStatus::Counting).await? {
            return Ok(retype(w));
        }
        let open = uncounted(&mut tx, id).await?;
        if open > 0 {
            return Ok(CountWrite::Uncounted(count(open)));
        }
        let diffs: Vec<(Uuid, Uuid, Uuid, Decimal)> = sqlx::query_as(
            "SELECT id, lot_id, storage_bin_id, diff_qty_base FROM stock_count_lines \
             WHERE count_id = $1 AND diff_qty_base <> 0 ORDER BY line_no",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let mut delta: HashMap<(Uuid, Uuid), Decimal> = HashMap::new();
        for (_, lot, bin, diff) in &diffs {
            *delta.entry((*lot, *bin)).or_default() += *diff;
        }
        let short = check_shortfalls(&mut tx, &delta).await?;
        if !short.is_empty() {
            return Ok(CountWrite::Shortfall(short));
        }
        let mut moves: Vec<NewMovement> = diffs
            .iter()
            .map(|(line_id, lot_id, bin_id, diff)| NewMovement {
                movement_type: MovementType::Adjustment,
                lot_id: *lot_id,
                bin_id: *bin_id,
                qty_base: *diff,
                source_line_id: *line_id,
            })
            .collect();
        moves.sort_by_key(|m| m.qty_base < Decimal::ZERO);
        let now: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        post_movements(&mut tx, SOURCE, now, user_id, &moves).await?;
        sqlx::query(
            "UPDATE stock_counts SET status = 'POSTED', posted_by = $2, posted_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<CountWrite<StockCountDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_count(&mut tx, id).await? else {
            return Ok(CountWrite::NotFound);
        };
        match locked.status {
            CountStatus::Counting => {}
            CountStatus::Posted => {
                let notes = format!("Huỷ phiếu {}", locked.number);
                match reverse_source(&mut tx, SOURCE, id, user_id, &notes).await? {
                    Reversal::Done(_) => {}
                    Reversal::BinsCounting(bins) => return Ok(CountWrite::BinsCounting(bins)),
                    Reversal::Shortfall(short) => return Ok(CountWrite::Shortfall(short)),
                }
            }
            other => return Ok(CountWrite::WrongStatus(other)),
        }
        sqlx::query(
            "UPDATE stock_counts SET status = 'CANCELLED', cancelled_by = $2, \
             cancelled_at = now(), cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        notification::enqueue_recall(&mut tx, NotificationEntity::StockCount, id).await?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CountWrite::Done(detail))
    }
}
