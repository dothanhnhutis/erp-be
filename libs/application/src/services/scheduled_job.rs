//! Việc hằng ngày của worker (giờ VN): chuyển lô tới ngày kiểm lại sang chờ kiểm nghiệm lại +
//! tạo thông báo cảnh báo kho + xoá thông báo cũ.
//!
//! Gọi [`DailyJobs::run_due`] định kỳ (vd mỗi phút). Mỗi việc chỉ chạy một lần mỗi ngày nhờ
//! dòng `scheduled_job_runs`, kể cả khi chạy nhiều worker. Nội dung cảnh báo tính lúc worker xử
//! lý job `notification.create`, không phải lúc lên lịch.
//!
//! Kiểm lại chạy ngay từ đầu ngày (không chờ giờ hẹn), và trước cảnh báo kho để cảnh báo phản
//! ánh trạng thái mới. Xuất kho vẫn tự chặn lô tới ngày kiểm lại khi job chưa chạy.

use chrono::{DateTime, Duration, Utc};
use domain::{
    entities::scheduled_job::{DailySchedule, ScheduledJob, vn_date},
    repositories::scheduled_job::ScheduledJobRepo,
};

use crate::errors::AppError;

/// Số thông báo xoá mỗi câu lệnh (giữ transaction ngắn).
const PURGE_BATCH: i64 = 1000;

/// Kết quả một lần kiểm tra lịch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DailyRun {
    /// Vừa chuyển lô tới ngày kiểm lại sang chờ kiểm nghiệm lại: số lô.
    pub retest_started: Option<u64>,
    /// Vừa xếp job thông báo cảnh báo kho của hôm nay.
    pub stock_alert_digest: bool,
    /// Vừa dọn thông báo cũ: số đã xoá.
    pub purged_notifications: Option<u64>,
}

pub struct DailyJobs<R: ScheduledJobRepo> {
    repo: R,
    schedule: DailySchedule,
    retention: Duration,
}

impl<R: ScheduledJobRepo> DailyJobs<R> {
    pub fn new(repo: R, schedule: DailySchedule, retention_days: u32) -> Self {
        Self {
            repo,
            schedule,
            retention: Duration::days(i64::from(retention_days)),
        }
    }

    /// Chạy các việc đã tới giờ mà hôm nay chưa chạy. Lỗi giữa chừng: việc chưa ghi nhận lần
    /// chạy sẽ được thử lại ở lần gọi sau; dọn dở thì phần còn lại để hôm sau.
    pub async fn run_due(&self, now: DateTime<Utc>) -> Result<DailyRun, AppError> {
        let retest_started = self.repo.start_due_retests(vn_date(now)).await?;
        let Some(today) = self.schedule.due(now) else {
            return Ok(DailyRun {
                retest_started,
                ..DailyRun::default()
            });
        };
        let stock_alert_digest = self.repo.start_stock_alert_digest(today).await?;
        let purged_notifications = if self
            .repo
            .claim(ScheduledJob::NotificationPurge, today)
            .await?
        {
            let before = now - self.retention;
            let mut total = 0;
            loop {
                let deleted = self.repo.purge_notifications(before, PURGE_BATCH).await?;
                total += deleted;
                if deleted < PURGE_BATCH as u64 {
                    break;
                }
            }
            Some(total)
        } else {
            None
        };
        Ok(DailyRun {
            retest_started,
            stock_alert_digest,
            purged_notifications,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, sync::Mutex};

    use chrono::{NaiveDate, NaiveTime, TimeZone};
    use domain::repositories::RepoError;

    use super::*;

    #[derive(Default)]
    struct FakeRuns {
        runs: Mutex<HashSet<(&'static str, NaiveDate)>>,
        /// Số thông báo cũ còn lại.
        old: Mutex<u64>,
        purge_before: Mutex<Vec<DateTime<Utc>>>,
        /// Số lô tới ngày kiểm lại mỗi lần chạy.
        due_retests: u64,
        /// Thứ tự gọi: kiểm lại phải trước cảnh báo kho.
        calls: Mutex<Vec<&'static str>>,
    }

    impl ScheduledJobRepo for FakeRuns {
        async fn start_due_retests(&self, run_date: NaiveDate) -> Result<Option<u64>, RepoError> {
            self.calls.lock().unwrap().push("retest");
            let first = self.claim(ScheduledJob::LotRetest, run_date).await?;
            Ok(first.then_some(self.due_retests))
        }

        async fn start_stock_alert_digest(&self, run_date: NaiveDate) -> Result<bool, RepoError> {
            self.calls.lock().unwrap().push("digest");
            self.claim(ScheduledJob::StockAlertDigest, run_date).await
        }

        async fn claim(&self, job: ScheduledJob, run_date: NaiveDate) -> Result<bool, RepoError> {
            Ok(self.runs.lock().unwrap().insert((job.as_str(), run_date)))
        }

        async fn purge_notifications(
            &self,
            before: DateTime<Utc>,
            limit: i64,
        ) -> Result<u64, RepoError> {
            self.purge_before.lock().unwrap().push(before);
            let mut old = self.old.lock().unwrap();
            let n = (*old).min(limit as u64);
            *old -= n;
            Ok(n)
        }
    }

    #[tokio::test]
    async fn runs_once_a_day_from_the_scheduled_time() {
        let jobs = DailyJobs::new(
            FakeRuns {
                old: Mutex::new(2500),
                due_retests: 3,
                ..Default::default()
            },
            DailySchedule::new(NaiveTime::from_hms_opt(7, 0, 0).unwrap()),
            180,
        );
        // 06:59 giờ VN: chưa tới giờ cảnh báo / dọn, nhưng kiểm lại chạy ngay từ đầu ngày.
        let early = Utc.with_ymd_and_hms(2026, 12, 1, 23, 59, 0).unwrap();
        assert_eq!(
            jobs.run_due(early).await.unwrap(),
            DailyRun {
                retest_started: Some(3),
                ..DailyRun::default()
            }
        );

        // 07:00 giờ VN: kiểm lại đã chạy hôm nay; chạy cảnh báo + dọn theo lô tới hết.
        let seven = Utc.with_ymd_and_hms(2026, 12, 2, 0, 0, 0).unwrap();
        assert_eq!(
            jobs.run_due(seven).await.unwrap(),
            DailyRun {
                retest_started: None,
                stock_alert_digest: true,
                purged_notifications: Some(2500),
            }
        );
        // Kiểm lại luôn được gọi trước cảnh báo kho.
        assert_eq!(
            *jobs.repo.calls.lock().unwrap(),
            ["retest", "retest", "digest"]
        );
        assert_eq!(jobs.repo.purge_before.lock().unwrap().len(), 3);
        assert_eq!(
            jobs.repo.purge_before.lock().unwrap()[0],
            seven - Duration::days(180)
        );

        // Cùng ngày (worker khởi động lại, hay worker khác): không chạy nữa.
        let later = Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap();
        assert_eq!(jobs.run_due(later).await.unwrap(), DailyRun::default());

        // Hôm sau chạy lại.
        let tomorrow = Utc.with_ymd_and_hms(2026, 12, 3, 1, 0, 0).unwrap();
        assert_eq!(
            jobs.run_due(tomorrow).await.unwrap(),
            DailyRun {
                retest_started: Some(3),
                stock_alert_digest: true,
                purged_notifications: Some(0),
            }
        );
    }
}
