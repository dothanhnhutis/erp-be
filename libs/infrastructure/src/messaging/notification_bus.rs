//! Kênh Redis pub/sub `erp:notifications` cho thông báo trong app.
//!
//! ```text
//! worker: commit thông báo ──PUBLISH {"kind":"created","id"}──▶ Redis ──▶ mọi instance API ──SSE──▶ trình duyệt
//! API:    user đọc / đọc hết ──PUBLISH {"kind":"read","user_id"}──▶ các tab khác của người đó
//! ```
//! - Message chỉ mang id; API tự đọc nội dung từ Postgres.
//! - Redis pub/sub không lưu message: subscriber mất kết nối thì bỏ lỡ message trong lúc đó →
//!   kết nối lại xong phát [`BusSignal::Reconnected`] để API báo trình duyệt tải lại.

use std::time::Duration;

use domain::{
    entities::notification::NotificationEvent,
    repositories::notification::{NotificationPublisher, PublishError},
};
use futures_lite::StreamExt;
use redis::{AsyncCommands, aio::ConnectionManager};
use tokio::sync::{mpsc, watch};

pub const CHANNEL: &str = "erp:notifications";

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// PING định kỳ để phát hiện kết nối chết (TCP nửa mở) thay vì chờ mãi.
const PING_EVERY: Duration = Duration::from_secs(30);
const PING_TIMEOUT: Duration = Duration::from_secs(5);
/// Hàng đợi giữa task subscribe và hub của API.
const SIGNAL_BUFFER: usize = 256;

/// Publish qua `ConnectionManager` dùng chung (tự kết nối lại).
#[derive(Clone)]
pub struct RedisNotificationPublisher {
    conn: ConnectionManager,
}

impl RedisNotificationPublisher {
    pub fn new(conn: ConnectionManager) -> Self {
        Self { conn }
    }
}

impl NotificationPublisher for RedisNotificationPublisher {
    async fn publish(&self, event: NotificationEvent) -> Result<(), PublishError> {
        let payload = serde_json::to_string(&event).map_err(|e| PublishError(e.to_string()))?;
        let mut conn = self.conn.clone();
        let _receivers: usize = conn
            .publish(CHANNEL, payload)
            .await
            .map_err(|e| PublishError(e.to_string()))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusSignal {
    Event(NotificationEvent),
    /// Vừa subscribe lại sau khi mất kết nối: có thể đã lỡ message.
    Reconnected,
}

/// Chạy task subscribe trên kết nối RIÊNG (pub/sub chiếm trọn kết nối, không dùng chung
/// `ConnectionManager`). Kết nối lại với backoff 1–30 s; dừng khi `shutdown` = true hoặc phía
/// nhận đóng.
pub fn spawn_subscriber(
    redis_url: &str,
    shutdown: watch::Receiver<bool>,
) -> Result<mpsc::Receiver<BusSignal>, redis::RedisError> {
    let client = redis::Client::open(redis_url)?;
    let (tx, rx) = mpsc::channel(SIGNAL_BUFFER);
    tokio::spawn(run(client, tx, shutdown));
    Ok(rx)
}

enum Flow {
    Stop,
}

/// Chờ tín hiệu tắt. Bọc lại để guard `watch::Ref` (không `Send`) không sống qua `select!`.
pub async fn stopped(shutdown: &mut watch::Receiver<bool>) {
    let _ = shutdown.wait_for(|stop| *stop).await;
}

async fn run(
    client: redis::Client,
    tx: mpsc::Sender<BusSignal>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut backoff = MIN_BACKOFF;
    let mut connected_before = false;
    loop {
        match session(
            &client,
            &tx,
            &mut shutdown,
            &mut backoff,
            &mut connected_before,
        )
        .await
        {
            Ok(Flow::Stop) => return,
            Err(e) => tracing::warn!("kênh thông báo Redis lỗi: {e}; kết nối lại sau {backoff:?}"),
        }
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            () = stopped(&mut shutdown) => return,
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn session(
    client: &redis::Client,
    tx: &mpsc::Sender<BusSignal>,
    shutdown: &mut watch::Receiver<bool>,
    backoff: &mut Duration,
    connected_before: &mut bool,
) -> Result<Flow, String> {
    let pubsub = client.get_async_pubsub().await.map_err(|e| e.to_string())?;
    let (mut sink, mut stream) = pubsub.split();
    sink.subscribe(CHANNEL).await.map_err(|e| e.to_string())?;
    *backoff = MIN_BACKOFF;
    if std::mem::replace(connected_before, true) {
        tracing::info!("đã subscribe lại kênh thông báo");
        if tx.send(BusSignal::Reconnected).await.is_err() {
            return Ok(Flow::Stop);
        }
    } else {
        tracing::info!(channel = CHANNEL, "đã subscribe kênh thông báo");
    }

    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
    loop {
        tokio::select! {
            () = stopped(shutdown) => return Ok(Flow::Stop),
            msg = stream.next() => {
                let Some(msg) = msg else {
                    return Err("kết nối bị đóng".into());
                };
                match serde_json::from_slice::<NotificationEvent>(msg.get_payload_bytes()) {
                    Ok(event) => {
                        if tx.send(BusSignal::Event(event)).await.is_err() {
                            return Ok(Flow::Stop);
                        }
                    }
                    Err(e) => tracing::warn!("bỏ qua message thông báo không hợp lệ: {e}"),
                }
            }
            _ = ping.tick() => {
                match tokio::time::timeout(PING_TIMEOUT, sink.ping::<redis::Value>()).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => return Err(format!("PING lỗi: {e}")),
                    Err(_) => return Err("PING quá hạn".into()),
                }
            }
        }
    }
}
