use chrono::{DateTime, NaiveDate, Utc};

use crate::{entities::scheduled_job::ScheduledJob, repositories::RepoError};

pub trait ScheduledJobRepo: Send + Sync {
    fn start_stock_alert_digest(
        &self,
        run_date: NaiveDate,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn start_vendor_invoice_due_digest(
        &self,
        run_date: NaiveDate,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn start_due_retests(
        &self,
        run_date: NaiveDate,
    ) -> impl Future<Output = Result<Option<u64>, RepoError>> + Send;

    fn claim(
        &self,
        job: ScheduledJob,
        run_date: NaiveDate,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;

    fn purge_notifications(
        &self,
        before: DateTime<Utc>,
        limit: i64,
    ) -> impl Future<Output = Result<u64, RepoError>> + Send;
}
