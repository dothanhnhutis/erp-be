//! Đọc/ghi `outbox_events` cho relay của erp-worker.
//! Phía ghi (cùng transaction nghiệp vụ) nằm trong từng repo, vd `PgUserRepo::create_pending`,
//! và đều đi qua [`insert`].

use domain::outbox::OutboxMessage;
use sqlx::{PgPool, Postgres, Transaction, types::uuid::Uuid};

/// Kênh `LISTEN` — trigger `trg_outbox_events_notify` gửi `NOTIFY` khi có event mới.
pub const NOTIFY_CHANNEL: &str = "outbox_events";

#[derive(Debug, sqlx::FromRow)]
pub struct OutboxRow {
    pub id: Uuid,
    pub topic: String,
    /// JSON dạng text, publish nguyên văn làm body message.
    pub payload: String,
    pub attempts: i32,
}

/// Ghi một event trong transaction nghiệp vụ `tx` → commit cùng dữ liệu, hoặc rollback cùng.
pub(crate) async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    message: &OutboxMessage,
) -> Result<(), sqlx::Error> {
    insert_at(tx, message, 0).await
}

/// Như [`insert`], nhưng relay chỉ publish sau `delay_secs` giây (`available_at`).
pub(crate) async fn insert_at(
    tx: &mut Transaction<'_, Postgres>,
    message: &OutboxMessage,
    delay_secs: u32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO outbox_events (topic, payload, available_at) \
         VALUES ($1, $2::jsonb, NOW() + $3::INT * INTERVAL '1 second')",
    )
    .bind(message.topic)
    .bind(&message.payload)
    .bind(i32::try_from(delay_secs).unwrap_or(i32::MAX))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Lấy các event đến hạn và KHOÁ chúng trong `tx` đến khi commit.
/// `SKIP LOCKED` → nhiều worker chạy song song không publish trùng.
pub async fn fetch_due(
    tx: &mut Transaction<'_, Postgres>,
    limit: i64,
) -> Result<Vec<OutboxRow>, sqlx::Error> {
    sqlx::query_as(
        r#"
        SELECT id, topic, payload::TEXT AS payload, attempts
        FROM outbox_events
        WHERE published_at IS NULL AND available_at <= NOW()
        ORDER BY created_at
        LIMIT $1
        FOR UPDATE SKIP LOCKED
        "#,
    )
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
}

pub async fn mark_published(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE outbox_events SET published_at = NOW(), last_error = NULL WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Publish lỗi → tăng `attempts`, hoãn lại theo backoff mũ: 2, 4, 8... tối đa 300 giây.
pub async fn mark_failed(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    error: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        UPDATE outbox_events
        SET attempts = attempts + 1,
            last_error = left($2, 1000),
            available_at = NOW() + make_interval(secs => LEAST(power(2, attempts + 1), 300))
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(error)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Xoá event đã publish quá `older_than_days` ngày. Trả số dòng đã xoá.
pub async fn purge_published(pool: &PgPool, older_than_days: i32) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "DELETE FROM outbox_events WHERE published_at < NOW() - make_interval(days => $1)",
    )
    .bind(older_than_days)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}
