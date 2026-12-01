//! erp-worker: chuyển `outbox_events` lên RabbitMQ (relay) và xử lý job (email kích hoạt,
//! đặt lại mật khẩu, báo đã đổi mật khẩu, tạo thông báo trong app + publish lên Redis...).
//!
//! ```text
//! Postgres outbox ──relay──▶ RabbitMQ erp.jobs ──consumer──▶ jobs::dispatch ──▶ SMTP
//! ```
//! - Mất kết nối RabbitMQ → kết nối lại với backoff 1s..30s; job vẫn nằm an toàn trong outbox/queue.
//! - SIGTERM / Ctrl-C → ngừng nhận job mới, chờ job đang chạy ack/nack xong rồi thoát.
//! - Chạy nhiều replica được: relay dùng `SKIP LOCKED`, queue chia đều message cho consumer.
//! - Lịch chạy hằng ngày (cảnh báo kho, dọn thông báo cũ) chạy riêng, không phụ thuộc RabbitMQ.

mod consumer;
mod jobs;
mod relay;
mod scheduler;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow};
use application::{
    jobs::topics,
    services::{
        activation_service::ActivationService, notification::NotificationDispatcher,
        password_reset_service::PasswordResetService, scheduled_job::DailyJobs,
        stock::alert::alert_settings,
    },
};
use domain::entities::scheduled_job::DailySchedule;
use infrastructure::{
    cache::connect::init_redis,
    mail::build_mailer,
    messaging::{notification_bus::RedisNotificationPublisher, rabbitmq},
    postgres::pool::create_db_pool,
    repositories::{
        notification::PgNotificationRepo, password_token_repo::PgPasswordTokenRepo,
        scheduled_job::PgScheduledJobRepo, user_repo::PgUserRepo,
    },
    storage::s3::S3Storage,
};
use lapin::{Connection, options::ConfirmSelectOptions};
use shared::config::WorkerConfig;
use sqlx::PgPool;
use tokio::{sync::watch, task::JoinSet};
use tracing_subscriber::EnvFilter;

use crate::jobs::JobContext;

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

#[tokio::main]
async fn main() -> Result<()> {
    // .env là tuỳ chọn: ở production biến môi trường đến từ secret store / orchestrator.
    let _ = dotenvy::dotenv();

    let config = WorkerConfig::from_env().context("đọc cấu hình worker")?;
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(&config.log_filter))
        .with_target(false)
        .init();

    let pool = create_db_pool(&config.database_url)
        .await
        .context("kết nối database")?;
    // Cấu hình mail sai → dừng ngay lúc khởi động, không đợi tới lúc gửi.
    let mailer = build_mailer(&config.mail).context("cấu hình gửi mail")?;
    // Publish thông báo trong app; `ConnectionManager` tự kết nối lại khi Redis tạm mất.
    let redis = init_redis(&config.redis_url)
        .await
        .context("kết nối Redis")?;

    let ctx = Arc::new(JobContext {
        activation: ActivationService::new(
            PgUserRepo::new(pool.clone()),
            PgPasswordTokenRepo::new(pool.clone()),
        ),
        password_reset: PasswordResetService::new(
            PgUserRepo::new(pool.clone()),
            PgPasswordTokenRepo::new(pool.clone()),
        ),
        notifications: NotificationDispatcher::new(
            PgNotificationRepo::new(pool.clone())
                .with_alert_settings(alert_settings(&config.stock_alerts)),
            RedisNotificationPublisher::new(redis),
        ),
        mailer,
        storage: S3Storage::new(&config.storage),
        web_app_url: config.web_app_url.clone(),
        activation_ttl: config.activation_token_ttl,
        password_reset_ttl: config.password_reset_token_ttl,
    });

    let shutdown = shutdown_signal();
    tracing::info!(app_env = %config.app_env, "erp-worker bắt đầu");

    let daily = DailyJobs::new(
        PgScheduledJobRepo::new(pool.clone()),
        DailySchedule::new(config.schedule.stock_alert_digest_at),
        config.schedule.notification_retention_days,
    );
    let scheduler = tokio::spawn(scheduler::run(daily, shutdown.clone()));

    let mut backoff = MIN_BACKOFF;
    loop {
        match run_session(&config.rabbitmq_url, &pool, &ctx, &shutdown, &mut backoff).await {
            Ok(()) => break,
            Err(e) => {
                tracing::error!("phiên RabbitMQ lỗi: {e:#}; kết nối lại sau {backoff:?}");
                let mut stop = shutdown.clone();
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = stop.wait_for(|s| *s) => break,
                }
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }

    // Vòng lặp chỉ thoát khi có tín hiệu dừng → lịch chạy cũng đang dừng.
    let _ = scheduler.await;
    pool.close().await;
    tracing::info!("erp-worker đã dừng");
    Ok(())
}

/// Một phiên kết nối RabbitMQ: relay + một consumer cho mỗi topic.
/// `Ok` = dừng theo tín hiệu; `Err` = có task lỗi (thường là mất kết nối) → caller kết nối lại.
async fn run_session(
    url: &str,
    pool: &PgPool,
    ctx: &Arc<JobContext>,
    shutdown: &watch::Receiver<bool>,
    backoff: &mut Duration,
) -> Result<()> {
    let conn = rabbitmq::connect(url).await.context("kết nối RabbitMQ")?;

    let setup = conn.create_channel().await?;
    rabbitmq::declare_topology(&setup, topics::ALL)
        .await
        .context("khai báo exchange/queue")?;
    let _ = setup.close(200, "topology ok".into()).await;

    *backoff = MIN_BACKOFF;
    tracing::info!("đã kết nối RabbitMQ");

    let mut tasks = JoinSet::new();
    tasks.spawn(relay::run(
        pool.clone(),
        confirm_channel(&conn).await?,
        shutdown.clone(),
    ));
    for &topic in topics::ALL {
        tasks.spawn(consumer::run(
            confirm_channel(&conn).await?,
            ctx.clone(),
            topic,
            shutdown.clone(),
        ));
    }

    while let Some(done) = tasks.join_next().await {
        let failure = match done {
            Ok(Ok(())) => continue,
            Ok(Err(e)) => e,
            Err(join) => anyhow!(join),
        };
        // Huỷ các task còn lại: message đang xử lý dở chưa ack sẽ được RabbitMQ giao lại.
        tasks.abort_all();
        let _ = conn.close(320, "worker restart".into()).await;
        return Err(failure);
    }

    let _ = conn.close(200, "shutdown".into()).await;
    Ok(())
}

/// Channel bật publisher confirm (relay publish + consumer publish vào queue retry).
async fn confirm_channel(conn: &Connection) -> Result<lapin::Channel> {
    let channel = conn.create_channel().await?;
    channel
        .confirm_select(ConfirmSelectOptions::default())
        .await?;
    Ok(channel)
}

fn shutdown_signal() -> watch::Receiver<bool> {
    let (tx, rx) = watch::channel(false);
    tokio::spawn(async move {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(unix)]
        let terminate = async {
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(mut sig) => {
                    sig.recv().await;
                }
                Err(_) => std::future::pending::<()>().await,
            }
        };
        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = ctrl_c => {}
            _ = terminate => {}
        }
        tracing::info!("nhận tín hiệu dừng: ngừng nhận job mới, chờ job đang chạy xong");
        let _ = tx.send(true);
    });
    rx
}
