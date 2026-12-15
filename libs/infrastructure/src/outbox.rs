use domain::outbox::OutboxMessage;
use sqlx::{PgPool, Postgres, Transaction, types::uuid::Uuid};

pub const NOTIFY_CHANNEL: &str = "outbox_events";

#[derive(Debug, sqlx::FromRow)]
pub struct OutboxRow {
    pub id: Uuid,
    pub topic: String,
    pub payload: String,
    pub attempts: i32,
}

pub(crate) async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    message: &OutboxMessage,
) -> Result<(), sqlx::Error> {
    insert_at(tx, message, 0).await
}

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

pub async fn purge_published(pool: &PgPool, older_than_days: i32) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "DELETE FROM outbox_events WHERE published_at < NOW() - make_interval(days => $1)",
    )
    .bind(older_than_days)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}
