//! Relay: `outbox_events` → RabbitMQ.
//! Thức dậy ngay khi có `NOTIFY outbox_events`, và poll dự phòng mỗi 5s (lỡ notification,
//! event đang chờ backoff tới hạn).

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use infrastructure::{messaging::rabbitmq, outbox};
use lapin::Channel;
use sqlx::{PgPool, postgres::PgListener};
use tokio::sync::watch;

const BATCH: i64 = 50;
const POLL_EVERY: Duration = Duration::from_secs(5);
const PURGE_EVERY: Duration = Duration::from_secs(3600);
const KEEP_PUBLISHED_DAYS: i32 = 7;

pub async fn run(
    pool: PgPool,
    channel: Channel,
    mut shutdown: watch::Receiver<bool>,
) -> Result<()> {
    let mut listener = PgListener::connect_with(&pool)
        .await
        .context("mở kết nối LISTEN")?;
    listener.listen(outbox::NOTIFY_CHANNEL).await?;
    tracing::info!("relay outbox bắt đầu");

    let mut last_purge: Option<Instant> = None;
    loop {
        // Xả hết các event đã đến hạn.
        while relay_batch(&pool, &channel).await? == BATCH as usize {
            let stopping = *shutdown.borrow(); // không giữ `Ref` (khoá đọc) qua `.await`
            if stopping {
                let _ = channel.close(200, "shutdown".into()).await;
                return Ok(());
            }
        }

        if last_purge.is_none_or(|t| t.elapsed() >= PURGE_EVERY) {
            match outbox::purge_published(&pool, KEEP_PUBLISHED_DAYS).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(deleted = n, "đã dọn outbox đã publish"),
                Err(e) => tracing::warn!("dọn outbox lỗi: {e}"),
            }
            last_purge = Some(Instant::now());
        }

        let stopping = tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => true,
            notification = listener.recv() => { notification.context("nhận NOTIFY")?; false }
            _ = tokio::time::sleep(POLL_EVERY) => false,
        };
        if stopping {
            // Đóng channel trước connection, tránh lapin tự đóng muộn và log lỗi giả.
            let _ = channel.close(200, "shutdown".into()).await;
            tracing::info!("relay outbox dừng");
            return Ok(());
        }
    }
}

/// Publish một lô event đến hạn. Trả số event đã lấy ra.
/// Publish lỗi → ghi `mark_failed` (backoff), commit phần đã xong, rồi trả `Err` để kết nối lại.
async fn relay_batch(pool: &PgPool, channel: &Channel) -> Result<usize> {
    let mut tx = pool.begin().await?;
    let rows = outbox::fetch_due(&mut tx, BATCH).await?;
    let fetched = rows.len();

    for row in rows {
        let published = rabbitmq::publish_confirmed(
            channel,
            rabbitmq::EXCHANGE,
            &row.topic,
            row.payload.as_bytes(),
            &row.id.to_string(),
            0,
        )
        .await;

        match published {
            Ok(()) => {
                outbox::mark_published(&mut tx, row.id).await?;
                tracing::debug!(id = %row.id, topic = %row.topic, "đã publish outbox");
            }
            Err(e) => {
                outbox::mark_failed(&mut tx, row.id, &e.to_string()).await?;
                tx.commit().await?;
                return Err(anyhow::Error::new(e).context(format!(
                    "publish outbox {} (topic {}, lần lỗi thứ {})",
                    row.id,
                    row.topic,
                    row.attempts + 1
                )));
            }
        }
    }

    tx.commit().await?;
    Ok(fetched)
}
