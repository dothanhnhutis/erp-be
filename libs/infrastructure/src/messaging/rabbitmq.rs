//! RabbitMQ (lapin): kết nối, khai báo topology, publish có xác nhận.
//!
//! Topology cho mỗi topic `t` (vd `email.activation`):
//! ```text
//! erp.jobs (direct) ──t──▶ queue t ──(nack, requeue=false)──▶ erp.jobs.dlx ──t──▶ queue t.dlq
//!                            ▲
//!   queue t.retry (TTL 30s) ─┘ hết TTL: dead-letter về erp.jobs với routing key t
//! ```
//! Đổi tham số queue (TTL, DLX) sau khi đã tạo → RabbitMQ báo PRECONDITION_FAILED:
//! phải xoá queue cũ (khi đã rỗng) rồi để worker khai báo lại.

use lapin::{
    BasicProperties, Channel, Confirmation, Connection, ConnectionProperties, ExchangeKind,
    options::{BasicPublishOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions},
    types::{AMQPValue, FieldTable},
};

pub const EXCHANGE: &str = "erp.jobs";
pub const DEAD_LETTER_EXCHANGE: &str = "erp.jobs.dlx";
/// Header đếm số lần đã thử xử lý (0 = lần đầu).
pub const ATTEMPT_HEADER: &str = "x-attempt";
pub const RETRY_DELAY_MS: u32 = 30_000;

pub fn retry_queue(topic: &str) -> String {
    format!("{topic}.retry")
}

pub fn dead_letter_queue(topic: &str) -> String {
    format!("{topic}.dlq")
}

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error(transparent)]
    Amqp(#[from] lapin::Error),
    #[error("broker từ chối message (nack)")]
    Nacked,
    #[error("message không tới được queue nào (unroutable)")]
    Unroutable,
}

pub async fn connect(url: &str) -> Result<Connection, lapin::Error> {
    Connection::connect(url, ConnectionProperties::default()).await
}

/// Khai báo exchange/queue/binding (idempotent). Gọi mỗi lần kết nối.
pub async fn declare_topology(channel: &Channel, topics: &[&str]) -> Result<(), lapin::Error> {
    let durable_exchange = ExchangeDeclareOptions {
        durable: true,
        ..Default::default()
    };
    let durable_queue = QueueDeclareOptions {
        durable: true,
        ..Default::default()
    };

    channel
        .exchange_declare(
            EXCHANGE.into(),
            ExchangeKind::Direct,
            durable_exchange,
            FieldTable::default(),
        )
        .await?;
    channel
        .exchange_declare(
            DEAD_LETTER_EXCHANGE.into(),
            ExchangeKind::Direct,
            durable_exchange,
            FieldTable::default(),
        )
        .await?;

    for &topic in topics {
        // Queue chính: message bị nack (requeue=false) → DLX, giữ nguyên routing key.
        let mut main_args = FieldTable::default();
        main_args.insert(
            "x-dead-letter-exchange".into(),
            AMQPValue::LongString(DEAD_LETTER_EXCHANGE.into()),
        );
        channel
            .queue_declare(topic.into(), durable_queue, main_args)
            .await?;
        channel
            .queue_bind(
                topic.into(),
                EXCHANGE.into(),
                topic.into(),
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await?;

        // Dead-letter queue: chờ người kiểm tra (RabbitMQ UI) rồi shovel lại hoặc bỏ.
        let dlq = dead_letter_queue(topic);
        channel
            .queue_declare(dlq.as_str().into(), durable_queue, FieldTable::default())
            .await?;
        channel
            .queue_bind(
                dlq.as_str().into(),
                DEAD_LETTER_EXCHANGE.into(),
                topic.into(),
                QueueBindOptions::default(),
                FieldTable::default(),
            )
            .await?;

        // Retry queue: không consumer; hết TTL thì quay lại exchange chính.
        let mut retry_args = FieldTable::default();
        retry_args.insert("x-message-ttl".into(), AMQPValue::LongUInt(RETRY_DELAY_MS));
        retry_args.insert(
            "x-dead-letter-exchange".into(),
            AMQPValue::LongString(EXCHANGE.into()),
        );
        retry_args.insert(
            "x-dead-letter-routing-key".into(),
            AMQPValue::LongString(topic.into()),
        );
        let retry = retry_queue(topic);
        channel
            .queue_declare(retry.as_str().into(), durable_queue, retry_args)
            .await?;
    }
    Ok(())
}

/// Publish message bền (persistent) và chờ broker xác nhận.
/// Channel phải bật `confirm_select` trước. `mandatory` → message không vào được queue nào là lỗi.
pub async fn publish_confirmed(
    channel: &Channel,
    exchange: &str,
    routing_key: &str,
    body: &[u8],
    message_id: &str,
    attempt: u32,
) -> Result<(), PublishError> {
    let mut headers = FieldTable::default();
    headers.insert(ATTEMPT_HEADER.into(), AMQPValue::LongUInt(attempt));

    let properties = BasicProperties::default()
        .with_delivery_mode(2) // persistent
        .with_content_type("application/json".into())
        .with_message_id(message_id.into())
        .with_headers(headers);

    let confirmation = channel
        .basic_publish(
            exchange.into(),
            routing_key.into(),
            BasicPublishOptions {
                mandatory: true,
                ..Default::default()
            },
            body,
            properties,
        )
        .await?
        .await?;

    match confirmation {
        Confirmation::Ack(None) => Ok(()),
        Confirmation::Ack(Some(_)) => Err(PublishError::Unroutable),
        Confirmation::Nack(_) => Err(PublishError::Nacked),
        // Channel chưa bật confirm: coi như đã gửi (không nên xảy ra).
        Confirmation::NotRequested => Ok(()),
    }
}

/// Đọc header `x-attempt` (chấp nhận mọi kiểu số nguyên AMQP); không có → 0.
pub fn attempt_of(properties: &BasicProperties) -> u32 {
    let Some(value) = properties
        .headers()
        .as_ref()
        .and_then(|h| h.inner().get(ATTEMPT_HEADER))
    else {
        return 0;
    };
    let n: i64 = match value {
        AMQPValue::ShortShortUInt(v) => i64::from(*v),
        AMQPValue::ShortShortInt(v) => i64::from(*v),
        AMQPValue::ShortUInt(v) => i64::from(*v),
        AMQPValue::ShortInt(v) => i64::from(*v),
        AMQPValue::LongUInt(v) => i64::from(*v),
        AMQPValue::LongInt(v) => i64::from(*v),
        AMQPValue::LongLongInt(v) => *v,
        _ => 0,
    };
    u32::try_from(n).unwrap_or(0)
}
