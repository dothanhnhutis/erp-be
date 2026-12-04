//! Việc định kỳ của worker: mỗi việc chạy đúng MỘT lần mỗi ngày (giờ Việt Nam), từ giờ hẹn trở
//! đi. Worker bật sau giờ hẹn thì chạy ngay trong ngày; ngày worker tắt cả ngày thì bỏ qua.

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveTime, Utc};

/// Việt Nam không có giờ mùa hè: UTC+7 cố định.
const VN_OFFSET_SECS: i32 = 7 * 3600;

/// Việc định kỳ (khớp CHECK `chk_scheduled_job_runs_job`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScheduledJob {
    /// Tạo thông báo cảnh báo kho hằng ngày.
    StockAlertDigest,
    /// Xoá thông báo cũ.
    NotificationPurge,
    /// Chuyển lô đã duyệt tới ngày kiểm lại sang chờ kiểm nghiệm lại (chạy từ đầu ngày).
    LotRetest,
}

impl ScheduledJob {
    pub const ALL: &'static [ScheduledJob] = &[
        ScheduledJob::StockAlertDigest,
        ScheduledJob::NotificationPurge,
        ScheduledJob::LotRetest,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ScheduledJob::StockAlertDigest => "stock_alert.digest",
            ScheduledJob::NotificationPurge => "notification.purge",
            ScheduledJob::LotRetest => "lot.retest",
        }
    }
}

/// Ngày theo giờ Việt Nam của thời điểm `now`.
pub fn vn_date(now: DateTime<Utc>) -> NaiveDate {
    let vn = FixedOffset::east_opt(VN_OFFSET_SECS).expect("UTC+7 hợp lệ");
    now.with_timezone(&vn).date_naive()
}

/// Chạy mỗi ngày từ `at` (giờ VN).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailySchedule {
    pub at: NaiveTime,
}

impl DailySchedule {
    pub fn new(at: NaiveTime) -> Self {
        Self { at }
    }

    /// Ngày (giờ VN) cần chạy tại thời điểm `now`: `Some` khi đã tới giờ hẹn của hôm nay. Việc
    /// đã chạy hôm nay hay chưa do bảng `scheduled_job_runs` quyết định.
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
        // 06:59 giờ VN = 23:59 UTC hôm trước → chưa tới giờ.
        assert_eq!(seven.due(utc(2026, 12, 1, 23, 59)), None);
        // Đúng 07:00 giờ VN = 00:00 UTC.
        assert_eq!(seven.due(utc(2026, 12, 2, 0, 0)), Some(day(2)));
        // 23:30 giờ VN vẫn là ngày 02 dù UTC đã là 16:30 cùng ngày.
        assert_eq!(seven.due(utc(2026, 12, 2, 16, 30)), Some(day(2)));
        // 00:10 giờ VN ngày 03 = 17:10 UTC ngày 02: ngày mới, chưa tới 07:00.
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
            ["stock_alert.digest", "notification.purge", "lot.retest"]
        );
    }
}
