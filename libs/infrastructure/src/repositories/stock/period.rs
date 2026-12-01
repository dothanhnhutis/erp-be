//! Khoá sổ kho theo tháng: `inventory_periods` + lịch sử + tồn cuối kỳ chụp lúc khoá.
//!
//! - Khoá / mở lại lấy advisory lock EXCLUSIVE `inventory_period_lock_key()`; trigger sổ kho lấy
//!   cùng khoá dạng SHARED cho tới hết transaction ghi sổ. Nên khi đã có khoá: mọi chứng từ đang
//!   ghi sổ đã commit (ảnh chụp đủ bút toán), chứng từ ghi sau chờ rồi thấy kỳ đã khoá.
//! - Tồn cuối kỳ M = tồn cuối kỳ M−1 (đã chụp) + bút toán của tháng M; kỳ đầu tiên cộng từ đầu
//!   sổ. Chỉ giữ (lô, vị trí) có lượng hoặc giá trị khác 0.

use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        inventory_period::{
            CountingCount, DraftDocument, InventoryPeriodDetail, InventoryPeriodList,
            InventoryPeriodRecord, PeriodAction, PeriodEventRecord, PeriodMonth, PeriodState,
            PeriodStatus,
        },
        notification::{NotificationEntity, NotificationType},
        purchase_order::UserRef,
        stock::StockDocKind,
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    repositories::{
        RepoError,
        inventory_period::{CloseWrite, InventoryPeriodRepo, ReopenWrite},
    },
};
use sqlx::{
    PgConnection, PgPool,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::user_ref;
use crate::{
    persistence::error::map_sqlx_error,
    postgres::tx::begin_as,
    repositories::{catalog::count, notification},
};

/// Số phiếu nháp liệt kê tối đa trong chi tiết kỳ (kèm tổng số).
const DRAFT_LIST_LIMIT: i64 = 100;

const LOCK: &str = "SELECT pg_advisory_xact_lock(inventory_period_lock_key())";

const STATE: &str = r#"
    SELECT (SELECT max(period) FROM inventory_periods WHERE status = 'CLOSED'),
           (SELECT date_trunc('month', min(movement_at) AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE
            FROM inventory_movements),
           date_trunc('month', now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE
"#;

const SELECT_PERIODS: &str = r#"
    SELECT p.period, p.status, p.closed_at,
           cu.id AS closed_by_id, cu.username AS closed_by_username, cu.email AS closed_by_email,
           p.reopened_at,
           ru.id AS reopened_by_id, ru.username AS reopened_by_username,
           ru.email AS reopened_by_email,
           p.reopen_reason,
           (SELECT count(*) FROM inventory_period_balances b WHERE b.period = p.period)
               AS balance_count,
           p.updated_at
    FROM inventory_periods p
    JOIN users cu ON cu.id = p.closed_by
    LEFT JOIN users ru ON ru.id = p.reopened_by
"#;

static SELECT_PERIOD: LazyLock<String> =
    LazyLock::new(|| format!("{SELECT_PERIODS} WHERE p.period = $1"));

static SELECT_ALL_PERIODS: LazyLock<String> =
    LazyLock::new(|| format!("{SELECT_PERIODS} ORDER BY p.period DESC"));

const SELECT_EVENTS: &str = r#"
    SELECT e.id, e.action, e.reason, u.id, u.username, u.email, e.created_at
    FROM inventory_period_events e JOIN users u ON u.id = e.created_by
    WHERE e.period = $1
    ORDER BY e.created_at, e.id
"#;

const SELECT_COUNTING: &str = r#"
    SELECT id, count_number, started_at FROM stock_counts
    WHERE status = 'COUNTING'
      AND started_at < ($1::DATE + INTERVAL '1 month')::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'
    ORDER BY started_at, count_number
"#;

/// Phiếu nháp có ngày chứng từ ≤ cuối kỳ `$1` (kiểm kê: bút toán đặt lúc ghi sổ → không xét).
/// `$2` = số dòng tối đa; cột cuối = tổng số trước khi cắt.
const SELECT_DRAFTS: &str = r#"
    WITH d AS (
        SELECT 'OPENING' AS kind, id, opening_number AS number, opening_date AS doc_date
        FROM stock_openings
        WHERE status = 'DRAFT' AND opening_date < $1::DATE + INTERVAL '1 month'
        UNION ALL
        SELECT 'GOODS_RECEIPT', id, gr_number, (received_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE
        FROM goods_receipts
        WHERE status = 'DRAFT'
          AND received_at < ($1::DATE + INTERVAL '1 month')::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'
        UNION ALL
        SELECT 'TRANSFER', id, transfer_number,
               (transferred_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE
        FROM stock_transfers
        WHERE status = 'DRAFT'
          AND transferred_at < ($1::DATE + INTERVAL '1 month')::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'
        UNION ALL
        SELECT 'ISSUE', id, issue_number, (issued_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE
        FROM stock_issues
        WHERE status = 'DRAFT'
          AND issued_at < ($1::DATE + INTERVAL '1 month')::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'
        UNION ALL
        SELECT 'ADJUSTMENT', id, adjustment_number,
               (adjusted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE
        FROM stock_adjustments
        WHERE status = 'DRAFT'
          AND adjusted_at < ($1::DATE + INTERVAL '1 month')::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'
    )
    SELECT kind, id, number, doc_date, count(*) OVER () FROM d
    ORDER BY doc_date, number LIMIT $2
"#;

const UPSERT_CLOSED: &str = r#"
    INSERT INTO inventory_periods (period, status, closed_at, closed_by)
    VALUES ($1, 'CLOSED', now(), $2)
    ON CONFLICT (period) DO UPDATE
    SET status = 'CLOSED', closed_at = now(), closed_by = $2,
        reopened_at = NULL, reopened_by = NULL, reopen_reason = NULL
"#;

/// `$1` kỳ khoá, `$2` kỳ khoá trước (NULL = kỳ đầu tiên, cộng từ đầu sổ).
const SNAPSHOT: &str = r#"
    INSERT INTO inventory_period_balances
        (period, lot_id, storage_bin_id, item_id, qty_base, value_vnd)
    SELECT $1, x.lot_id, x.storage_bin_id, x.item_id, sum(x.qty_base), sum(x.value_vnd)
    FROM (
        SELECT b.lot_id, b.storage_bin_id, b.item_id, b.qty_base, b.value_vnd
        FROM inventory_period_balances b WHERE b.period = $2
        UNION ALL
        SELECT m.lot_id, m.storage_bin_id, m.item_id, m.qty_base, m.value_vnd
        FROM inventory_movements m
        WHERE m.movement_at >= COALESCE(
                  ($2::DATE + INTERVAL '1 month')::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh',
                  '-infinity')
          AND m.movement_at < ($1::DATE + INTERVAL '1 month')::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'
    ) x
    GROUP BY x.lot_id, x.storage_bin_id, x.item_id
    HAVING sum(x.qty_base) <> 0 OR sum(x.value_vnd) <> 0
"#;

const INSERT_EVENT: &str = "INSERT INTO inventory_period_events (period, action, reason, \
     created_by) VALUES ($1, $2, $3, $4) RETURNING id";

#[derive(Clone)]
pub struct PgInventoryPeriodRepo {
    pool: PgPool,
}

impl PgInventoryPeriodRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(sqlx::FromRow)]
struct PeriodRow {
    period: NaiveDate,
    status: String,
    closed_at: DateTime<Utc>,
    closed_by_id: Uuid,
    closed_by_username: Option<String>,
    closed_by_email: String,
    reopened_at: Option<DateTime<Utc>>,
    reopened_by_id: Option<Uuid>,
    reopened_by_username: Option<String>,
    reopened_by_email: Option<String>,
    reopen_reason: Option<String>,
    balance_count: i64,
    updated_at: DateTime<Utc>,
}

impl TryFrom<PeriodRow> for InventoryPeriodRecord {
    type Error = DomainError;
    fn try_from(r: PeriodRow) -> Result<Self, Self::Error> {
        Ok(InventoryPeriodRecord {
            period: PeriodMonth::of(r.period),
            status: PeriodStatus::from_str(&r.status)?,
            closed_at: r.closed_at,
            closed_by: UserRef {
                id: r.closed_by_id,
                username: r.closed_by_username,
                email: r.closed_by_email,
            },
            reopened_at: r.reopened_at,
            reopened_by: user_ref(
                r.reopened_by_id,
                r.reopened_by_username,
                r.reopened_by_email,
            ),
            reopen_reason: r.reopen_reason,
            balance_count: count(r.balance_count),
            updated_at: r.updated_at,
        })
    }
}

/// (id, thao tác, lý do, người: id / username / email, lúc).
type EventRow = (
    Uuid,
    String,
    Option<String>,
    Uuid,
    Option<String>,
    String,
    DateTime<Utc>,
);

async fn state(conn: &mut PgConnection) -> Result<PeriodState, RepoError> {
    let (latest, first, current): (Option<NaiveDate>, Option<NaiveDate>, NaiveDate) =
        sqlx::query_as(STATE)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    Ok(PeriodState {
        latest_closed: latest.map(PeriodMonth::of),
        first_movement: first.map(PeriodMonth::of),
        current: PeriodMonth::of(current),
    })
}

async fn counting(
    conn: &mut PgConnection,
    period: PeriodMonth,
) -> Result<Vec<CountingCount>, RepoError> {
    let rows: Vec<(Uuid, String, DateTime<Utc>)> = sqlx::query_as(SELECT_COUNTING)
        .bind(period.first_day())
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|(id, count_number, started_at)| CountingCount {
            id,
            count_number,
            started_at,
        })
        .collect())
}

/// Chi tiết một kỳ (đọc trong transaction đang có hoặc một kết nối thường).
async fn detail(
    conn: &mut PgConnection,
    period: PeriodMonth,
) -> Result<InventoryPeriodDetail, RepoError> {
    let state = state(conn).await?;
    let record: Option<PeriodRow> = sqlx::query_as(SELECT_PERIOD.as_str())
        .bind(period.first_day())
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let events: Vec<EventRow> = sqlx::query_as(SELECT_EVENTS)
        .bind(period.first_day())
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let counting = counting(conn, period).await?;
    let drafts: Vec<(String, Uuid, String, NaiveDate, i64)> = sqlx::query_as(SELECT_DRAFTS)
        .bind(period.first_day())
        .bind(DRAFT_LIST_LIMIT)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let draft_count = drafts.first().map_or(0, |d| count(d.4));
    Ok(InventoryPeriodDetail {
        period,
        record: record.map(TryInto::try_into).transpose()?,
        events: events
            .into_iter()
            .map(|(id, action, reason, uid, username, email, created_at)| {
                Ok(PeriodEventRecord {
                    id,
                    action: PeriodAction::from_str(&action)?,
                    reason,
                    created_by: UserRef {
                        id: uid,
                        username,
                        email,
                    },
                    created_at,
                })
            })
            .collect::<Result<_, DomainError>>()?,
        state,
        counting,
        drafts: drafts
            .into_iter()
            .map(|(kind, id, number, doc_date, _)| {
                Ok(DraftDocument {
                    kind: StockDocKind::from_str(&kind)?,
                    id,
                    number,
                    doc_date,
                })
            })
            .collect::<Result<_, DomainError>>()?,
        draft_count,
    })
}

async fn insert_event(
    conn: &mut PgConnection,
    period: PeriodMonth,
    action: PeriodAction,
    reason: Option<&str>,
    user_id: Uuid,
) -> Result<Uuid, RepoError> {
    sqlx::query_scalar(INSERT_EVENT)
        .bind(period.first_day())
        .bind(action.as_str())
        .bind(reason)
        .bind(user_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

impl InventoryPeriodRepo for PgInventoryPeriodRepo {
    async fn list(&self) -> Result<InventoryPeriodList, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let state = state(&mut conn).await?;
        let rows: Vec<PeriodRow> = sqlx::query_as(SELECT_ALL_PERIODS.as_str())
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        Ok(InventoryPeriodList {
            items: rows
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, DomainError>>()?,
            state,
        })
    }

    async fn find(&self, period: PeriodMonth) -> Result<InventoryPeriodDetail, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        detail(&mut conn, period).await
    }

    async fn close(
        &self,
        period: PeriodMonth,
        user_id: Uuid,
        actor: &str,
    ) -> Result<CloseWrite, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        // Chờ mọi chứng từ đang ghi sổ commit; chứng từ ghi sau chờ tới khi khoá xong.
        sqlx::query(LOCK)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let st = state(&mut tx).await?;
        let counting = counting(&mut tx, period).await?;
        if let Some(blocker) = st.close_blocker(period, &counting) {
            return Ok(CloseWrite::Blocked(blocker));
        }
        sqlx::query(UPSERT_CLOSED)
            .bind(period.first_day())
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query(SNAPSHOT)
            .bind(period.first_day())
            .bind(st.latest_closed.map(PeriodMonth::first_day))
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        insert_event(&mut tx, period, PeriodAction::Close, None, user_id).await?;
        let detail = detail(&mut tx, period).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(CloseWrite::Done(Box::new(detail)))
    }

    async fn reopen(
        &self,
        period: PeriodMonth,
        reason: &str,
        user_id: Uuid,
        actor: &str,
    ) -> Result<ReopenWrite, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        sqlx::query(LOCK)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        if let Some(blocker) = state(&mut tx).await?.reopen_blocker(period) {
            return Ok(ReopenWrite::Blocked(blocker));
        }
        sqlx::query("DELETE FROM inventory_period_balances WHERE period = $1")
            .bind(period.first_day())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let updated = sqlx::query(
            "UPDATE inventory_periods SET status = 'OPEN', reopened_at = now(), \
             reopened_by = $2, reopen_reason = $3 WHERE period = $1 AND status = 'CLOSED'",
        )
        .bind(period.first_day())
        .bind(user_id)
        .bind(reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
        if updated != 1 {
            return Err(RepoError::Unexpected(
                format!("kỳ {period} là kỳ khoá gần nhất nhưng không có dòng CLOSED").into(),
            ));
        }
        let event_id =
            insert_event(&mut tx, period, PeriodAction::Reopen, Some(reason), user_id).await?;
        notification::enqueue(
            &mut tx,
            &CreateNotificationJob::new(
                NotificationType::InventoryPeriodReopened,
                NotificationEntity::InventoryPeriod,
                event_id,
                Some(user_id),
            ),
        )
        .await?;
        let detail = detail(&mut tx, period).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(ReopenWrite::Done(Box::new(detail)))
    }
}
