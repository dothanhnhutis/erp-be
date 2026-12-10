//! Lịch chạy hằng ngày của worker: khoá theo dòng `scheduled_job_runs (job, run_date)`.

use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        scheduled_job::ScheduledJob,
    },
    outbox::CreateNotificationJob,
    repositories::{RepoError, scheduled_job::ScheduledJobRepo},
};
use sqlx::{
    PgConnection, PgPool,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use crate::{
    persistence::error::map_sqlx_error, postgres::tx::begin_as, repositories::notification,
};

const SYSTEM_ACTOR: &str = "SYSTEM";

/// Lô đã duyệt tới ngày kiểm lại hoặc tới hạn dùng (`$1` = ngày chạy, giờ VN) → chờ kiểm
/// nghiệm lại; mỗi lô một dòng hồ sơ QC, người = hệ thống (NULL). Hạn dùng hiệu lực: của lô (tự
/// sản xuất / đã gia hạn), không thì của lô NCC. Các dòng cùng transaction có cùng `created_at` —
/// thông báo gộp tìm lại cả lần chạy từ id một dòng. Trả id các dòng hồ sơ.
const START_DUE_RETESTS: &str = r#"
    WITH due AS (
        SELECT l.id, COALESCE(l.expiry_date, vl.expiry_date) AS expiry, l.retest_date
        FROM lots l
        LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id
        WHERE l.status = 'RELEASED'
          AND (l.retest_date <= $1 OR COALESCE(l.expiry_date, vl.expiry_date) <= $1)
    ),
    moved AS (
        UPDATE lots
        SET status = 'RETEST',
            qc_notes = CASE
                WHEN due.expiry <= $1 THEN 'Tới hạn dùng ' || to_char(due.expiry, 'DD/MM/YYYY')
                ELSE 'Tới ngày kiểm lại ' || to_char(due.retest_date, 'DD/MM/YYYY')
            END
        FROM due
        WHERE lots.id = due.id AND lots.status = 'RELEASED'
        RETURNING lots.id, lots.qc_notes
    )
    INSERT INTO lot_status_events (lot_id, from_status, to_status, notes, created_by)
    SELECT id, 'RELEASED', 'RETEST', qc_notes, NULL FROM moved ORDER BY id
    RETURNING id
"#;

/// Chèn dòng lần chạy; `false` = đã có (worker khác / lần trước đã chạy hôm nay).
async fn insert_run(
    conn: &mut PgConnection,
    job: ScheduledJob,
    run_date: NaiveDate,
) -> Result<bool, RepoError> {
    let inserted = sqlx::query(
        "INSERT INTO scheduled_job_runs (job, run_date) VALUES ($1, $2) \
         ON CONFLICT (job, run_date) DO NOTHING",
    )
    .bind(job.as_str())
    .bind(run_date)
    .execute(conn)
    .await
    .map_err(map_sqlx_error)?
    .rows_affected();
    Ok(inserted == 1)
}

#[derive(Clone)]
pub struct PgScheduledJobRepo {
    pool: PgPool,
}

impl PgScheduledJobRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl ScheduledJobRepo for PgScheduledJobRepo {
    async fn start_stock_alert_digest(&self, run_date: NaiveDate) -> Result<bool, RepoError> {
        let mut tx = begin_as(&self.pool, SYSTEM_ACTOR)
            .await
            .map_err(map_sqlx_error)?;
        if !insert_run(&mut tx, ScheduledJob::StockAlertDigest, run_date).await? {
            return Ok(false);
        }
        // "Chứng từ" của thông báo = lần chạy này (không có bảng riêng, chỉ cần id duy nhất).
        notification::enqueue(
            &mut tx,
            &CreateNotificationJob::new(
                NotificationType::StockAlertDigest,
                NotificationEntity::StockAlert,
                Uuid::now_v7(),
                None,
            ),
        )
        .await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(true)
    }

    async fn start_due_retests(&self, run_date: NaiveDate) -> Result<Option<u64>, RepoError> {
        let mut tx = begin_as(&self.pool, SYSTEM_ACTOR)
            .await
            .map_err(map_sqlx_error)?;
        if !insert_run(&mut tx, ScheduledJob::LotRetest, run_date).await? {
            return Ok(None);
        }
        let events: Vec<Uuid> = sqlx::query_scalar(START_DUE_RETESTS)
            .bind(run_date)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        // "Chứng từ" của thông báo gộp = một dòng hồ sơ QC của lần chạy.
        if let Some(first) = events.iter().min() {
            notification::enqueue(
                &mut tx,
                &CreateNotificationJob::new(
                    NotificationType::LotRetestDue,
                    NotificationEntity::StockAlert,
                    *first,
                    None,
                ),
            )
            .await?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(Some(events.len() as u64))
    }

    async fn claim(&self, job: ScheduledJob, run_date: NaiveDate) -> Result<bool, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        insert_run(&mut conn, job, run_date).await
    }

    async fn purge_notifications(
        &self,
        before: DateTime<Utc>,
        limit: i64,
    ) -> Result<u64, RepoError> {
        // Người nhận xoá theo (ON DELETE CASCADE). Bảng không audit.
        let deleted = sqlx::query(
            "DELETE FROM notifications WHERE id IN ( \
                 SELECT id FROM notifications WHERE created_at < $1 \
                 ORDER BY created_at LIMIT $2)",
        )
        .bind(before)
        .bind(limit)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
        Ok(deleted)
    }
}
