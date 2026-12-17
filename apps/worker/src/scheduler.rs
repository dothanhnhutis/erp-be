use std::time::Duration;

use application::services::scheduled_job::DailyJobs;
use chrono::Utc;
use infrastructure::repositories::scheduled_job::PgScheduledJobRepo;
use tokio::sync::watch;

const TICK: Duration = Duration::from_secs(60);

pub async fn run(jobs: DailyJobs<PgScheduledJobRepo>, mut shutdown: watch::Receiver<bool>) {
    tracing::info!("lịch chạy hằng ngày bắt đầu");
    loop {
        match jobs.run_due(Utc::now()).await {
            Ok(run) => {
                if let Some(lots) = run.retest_started {
                    tracing::info!(
                        lots,
                        "đã chuyển lô tới ngày kiểm lại sang chờ kiểm nghiệm lại"
                    );
                }
                if run.stock_alert_digest {
                    tracing::info!("đã xếp thông báo cảnh báo kho hôm nay");
                }
                if run.vendor_invoice_due_digest {
                    tracing::info!("đã xếp thông báo hoá đơn NCC đến hạn hôm nay");
                }
                if let Some(deleted) = run.purged_notifications {
                    tracing::info!(deleted, "đã dọn thông báo cũ");
                }
            }
            Err(e) => tracing::warn!("lịch chạy hằng ngày lỗi: {e}; thử lại sau {TICK:?}"),
        }
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => break,
            _ = tokio::time::sleep(TICK) => {}
        }
    }
    tracing::info!("lịch chạy hằng ngày dừng");
}
