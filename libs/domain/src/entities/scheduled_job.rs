use chrono::{DateTime, FixedOffset, NaiveDate, NaiveTime, Utc};

const VN_OFFSET_SECS: i32 = 7 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScheduledJob {
    StockAlertDigest,
    NotificationPurge,
    LotRetest,
    VendorInvoiceDueDigest,
}

impl ScheduledJob {
    pub const ALL: &'static [ScheduledJob] = &[
        ScheduledJob::StockAlertDigest,
        ScheduledJob::NotificationPurge,
        ScheduledJob::LotRetest,
        ScheduledJob::VendorInvoiceDueDigest,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ScheduledJob::StockAlertDigest => "stock_alert.digest",
            ScheduledJob::NotificationPurge => "notification.purge",
            ScheduledJob::LotRetest => "lot.retest",
            ScheduledJob::VendorInvoiceDueDigest => "vendor_invoice.due_digest",
        }
    }
}

pub fn vn_date(now: DateTime<Utc>) -> NaiveDate {
    let vn = FixedOffset::east_opt(VN_OFFSET_SECS).expect("UTC+7 hợp lệ");
    now.with_timezone(&vn).date_naive()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailySchedule {
    pub at: NaiveTime,
}

impl DailySchedule {
    pub fn new(at: NaiveTime) -> Self {
        Self { at }
    }

    pub fn due(&self, now: DateTime<Utc>) -> Option<NaiveDate> {
        let vn = FixedOffset::east_opt(VN_OFFSET_SECS).expect("UTC+7 hợp lệ");
        let local = now.with_timezone(&vn);
        (local.time() >= self.at).then(|| local.date_naive())
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn due_from_the_scheduled_time_in_vietnam() {
        let seven = DailySchedule::new(NaiveTime::from_hms_opt(7, 0, 0).unwrap());
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        assert_eq!(seven.due(utc(2026, 12, 1, 23, 59)), None);
        assert_eq!(seven.due(utc(2026, 12, 2, 0, 0)), Some(day(2)));
        assert_eq!(seven.due(utc(2026, 12, 2, 16, 30)), Some(day(2)));
        assert_eq!(seven.due(utc(2026, 12, 2, 17, 10)), None);
        assert_eq!(vn_date(utc(2026, 12, 2, 17, 10)), day(3));

        let midnight = DailySchedule::new(NaiveTime::MIN);
        assert_eq!(midnight.due(utc(2026, 12, 2, 17, 0)), Some(day(3)));
    }

    #[test]
    fn job_names_match_the_db_check() {
        let names: Vec<_> = ScheduledJob::ALL.iter().map(|j| j.as_str()).collect();
        assert_eq!(
            names,
            [
                "stock_alert.digest",
                "notification.purge",
                "lot.retest",
                "vendor_invoice.due_digest"
            ]
        );
    }
}
