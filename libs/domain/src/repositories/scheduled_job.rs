//! Lịch chạy hằng ngày của worker. Dòng `scheduled_job_runs (job, run_date)` là khoá: worker nào
//! chèn được thì làm, nên chạy nhiều worker mỗi việc vẫn chỉ chạy một lần mỗi ngày.

use chrono::{DateTime, NaiveDate, Utc};

use crate::{entities::scheduled_job::ScheduledJob, repositories::RepoError};

pub trait ScheduledJobRepo: Send + Sync {
    /// Một transaction: ghi lần chạy `stock_alert.digest` của `run_date` + xếp job tạo thông báo
    /// `STOCK_ALERT_DIGEST` (nội dung tính lúc worker xử lý job). `false` = hôm nay đã chạy.
    fn start_stock_alert_digest(
        &self,
        run_date: NaiveDate,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    /// Một transaction: ghi lần chạy `lot.retest` của `run_date`; chuyển mọi lô RELEASED có
    /// `retest_date <= run_date` sang RETEST (hồ sơ QC ghi người = hệ thống); có lô thì xếp MỘT
    /// job thông báo `LOT_RETEST_DUE`. `None` = hôm nay đã chạy; `Some(n)` = số lô đã chuyển.
    /// Lấy mọi lô quá ngày (không chỉ đúng ngày) nên ngày worker tắt được bù ở lần chạy sau.
    fn start_due_retests(
        &self,
        run_date: NaiveDate,
    ) -> impl Future<Output = Result<Option<u64>, RepoError>> + Send;

    /// Ghi lần chạy `job` của `run_date`; `false` = hôm nay đã chạy.
    fn claim(
        &self,
        job: ScheduledJob,
        run_date: NaiveDate,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    /// Xoá tối đa `limit` thông báo tạo trước `before` (người nhận xoá theo). Trả số đã xoá.
    fn purge_notifications(
        &self,
        before: DateTime<Utc>,
        limit: i64,
    ) -> impl Future<Output = Result<u64, RepoError>> + Send;
}
