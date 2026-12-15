use std::sync::Arc;

use anyhow::{Result, anyhow};
use futures_lite::StreamExt;
use infrastructure::messaging::rabbitmq::{self, RETRY_DELAY_MS, attempt_of};
use lapin::{
    Channel,
    message::Delivery,
    options::{
        BasicAckOptions, BasicCancelOptions, BasicConsumeOptions, BasicNackOptions, BasicQosOptions,
    },
    types::FieldTable,
};
use tokio::{sync::watch, task::JoinSet};

use crate::jobs::{self, JobContext, JobError};

const PREFETCH: u16 = 8;
pub const MAX_ATTEMPTS: u32 = 5;

pub async fn run(
    channel: Channel,
    ctx: Arc<JobContext>,
    queue: &'static str,
    mut shutdown: watch::Receiver<bool>,
) -> Result<()> {
    channel
        .basic_qos(PREFETCH, BasicQosOptions::default())
        .await?;
    let mut consumer = channel
        .basic_consume(
            queue.into(),
            "".into(),
            BasicConsumeOptions::default(),
            FieldTable::default(),
        )
        .await?;
    let tag = consumer.tag();
    tracing::info!(queue, "bắt đầu consume");

    let mut in_flight = JoinSet::new();
    loop {
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => break,
            delivery = consumer.next() => match delivery {
                Some(Ok(delivery)) => {
                    in_flight.spawn(handle(channel.clone(), ctx.clone(), queue, delivery));
                }
                Some(Err(e)) => return Err(e.into()),
                None => return Err(anyhow!("consumer của queue {queue} bị đóng")),
            },
            Some(done) = in_flight.join_next(), if !in_flight.is_empty() => log_done(queue, done),
        }
    }

    if let Err(e) = channel
        .basic_cancel(tag, BasicCancelOptions::default())
        .await
    {
        tracing::warn!(queue, "huỷ consumer lỗi: {e}");
    }
    while let Some(done) = in_flight.join_next().await {
        log_done(queue, done);
    }
    drop(consumer);
    let _ = channel.close(200, "shutdown".into()).await;
    tracing::info!(queue, "đã dừng consume");
    Ok(())
}

fn log_done(queue: &str, done: Result<Result<()>, tokio::task::JoinError>) {
    match done {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::error!(queue, "ack/nack lỗi: {e:#}"),
        Err(e) => tracing::error!(queue, "task xử lý message panic/huỷ: {e}"),
    }
}

async fn handle(
    channel: Channel,
    ctx: Arc<JobContext>,
    queue: &'static str,
    delivery: Delivery,
) -> Result<()> {
    let attempt = attempt_of(&delivery.properties);
    let message_id = delivery
        .properties
        .message_id()
        .as_ref()
        .map(|id| id.as_str().to_owned())
        .unwrap_or_default();

    match jobs::dispatch(&ctx, queue, &delivery.data).await {
        Ok(()) => {
            delivery.ack(BasicAckOptions::default()).await?;
            tracing::info!(queue, %message_id, attempt, "job xong");
        }
        Err(JobError::Transient(reason)) if attempt + 1 < MAX_ATTEMPTS => {
            tracing::warn!(
                queue, %message_id, attempt,
                "lỗi tạm thời, thử lại sau {}s: {reason}",
                RETRY_DELAY_MS / 1000
            );
            let retry = rabbitmq::retry_queue(queue);
            match rabbitmq::publish_confirmed(
                &channel,
                "",
                &retry,
                &delivery.data,
                &message_id,
                attempt + 1,
            )
            .await
            {
                Ok(()) => {
                    delivery.ack(BasicAckOptions::default()).await?;
                }
                Err(e) => {
                    tracing::warn!(queue, %message_id, "publish retry lỗi, requeue: {e}");
                    delivery
                        .nack(BasicNackOptions {
                            requeue: true,
                            ..Default::default()
                        })
                        .await?;
                }
            }
        }
        Err(e) => {
            tracing::error!(queue, %message_id, attempt, "chuyển vào DLQ: {e}");
            delivery
                .nack(BasicNackOptions {
                    requeue: false,
                    ..Default::default()
                })
                .await?;
        }
    }
    Ok(())
}
