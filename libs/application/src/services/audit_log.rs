use chrono::{DateTime, Days, FixedOffset, Months, NaiveDate, NaiveTime, Utc};
use domain::{
    entities::audit_log::AUDIT_TABLES,
    permissions::AuditLogView,
    repositories::audit_log::{AuditLogFilter, AuditLogRepo},
};
use uuid::Uuid;

use crate::{
    authz::Granted,
    dto::audit_log::{
        AuditLogDetailResponse, AuditLogListQuery, AuditLogPage, AuditTableResponse, CursorParam,
        DEFAULT_AUDIT_LIMIT,
    },
    errors::AppError,
    services::stock::{check_date_range, today_vn},
};

pub const AUDIT_LOG_NOT_FOUND: &str = "Không tìm thấy dòng nhật ký";
pub const RANGE_TOO_LONG: &str = "Mỗi lần chỉ xem được tối đa 1 năm nhật ký; hãy chọn khoảng \
     ngày ngắn hơn";
pub const DATE_OUT_OF_RANGE: &str = "Ngày không hợp lệ";

const DEFAULT_DAYS: u64 = 7;
const MAX_MONTHS: Months = Months::new(12);

pub struct AuditLogService<R: AuditLogRepo> {
    repo: R,
}

fn start_of_day(date: NaiveDate) -> Option<DateTime<Utc>> {
    let vn = FixedOffset::east_opt(7 * 3600)?;
    date.and_time(NaiveTime::MIN)
        .and_local_timezone(vn)
        .single()
        .map(|t| t.to_utc())
}

fn period(
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    today: NaiveDate,
) -> Result<(DateTime<Utc>, DateTime<Utc>), AppError> {
    let invalid = || AppError::Validation(DATE_OUT_OF_RANGE.into());
    let to = to.unwrap_or(today);
    let from = match from {
        Some(from) => from,
        None => to
            .checked_sub_days(Days::new(DEFAULT_DAYS - 1))
            .ok_or_else(invalid)?,
    };
    check_date_range(Some(from), Some(to))?;
    if from
        .checked_add_months(MAX_MONTHS)
        .is_none_or(|max| to > max)
    {
        return Err(AppError::Validation(RANGE_TOO_LONG.into()));
    }
    let until = to.succ_opt().and_then(start_of_day).ok_or_else(invalid)?;
    Ok((start_of_day(from).ok_or_else(invalid)?, until))
}

impl<R: AuditLogRepo> AuditLogService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<AuditLogView>,
        query: AuditLogListQuery,
    ) -> Result<AuditLogPage, AppError> {
        let (from, until) = period(query.from, query.to, today_vn())?;
        let filter = AuditLogFilter {
            table_name: query.table_name,
            record_id: query.record_id,
            action: query.action,
            changed_by: query.changed_by.map(|p| p.0),
            transaction_id: query.transaction_id,
            from,
            until,
        };
        let slice = self
            .repo
            .list(
                &filter,
                query.cursor.map(|c| c.0),
                query.limit.unwrap_or(DEFAULT_AUDIT_LIMIT),
            )
            .await?;
        Ok(AuditLogPage {
            items: slice.items.into_iter().map(Into::into).collect(),
            next_cursor: slice.next.map(CursorParam::encode),
        })
    }

    pub async fn get(
        &self,
        _granted: Granted<AuditLogView>,
        id: Uuid,
        changed_at: DateTime<Utc>,
    ) -> Result<AuditLogDetailResponse, AppError> {
        self.repo
            .find(id, changed_at)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(AUDIT_LOG_NOT_FOUND.into()))
    }

    pub fn tables(&self, _granted: Granted<AuditLogView>) -> Vec<AuditTableResponse> {
        AUDIT_TABLES.iter().map(Into::into).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn range(from: Option<NaiveDate>, to: Option<NaiveDate>) -> Result<(String, String), AppError> {
        period(from, to, day(2026, 12, 17)).map(|(a, b)| (a.to_rfc3339(), b.to_rfc3339()))
    }

    #[test]
    fn default_is_the_last_seven_days_in_vietnam_time() {
        assert_eq!(
            range(None, None).unwrap(),
            (
                "2026-12-10T17:00:00+00:00".into(),
                "2026-12-17T17:00:00+00:00".into()
            )
        );
        assert_eq!(
            range(None, Some(day(2026, 3, 7))).unwrap().0,
            "2026-02-28T17:00:00+00:00"
        );
    }

    #[test]
    fn range_is_limited_to_one_year() {
        assert!(range(Some(day(2025, 12, 17)), Some(day(2026, 12, 17))).is_ok());
        for (from, to) in [
            (Some(day(2025, 12, 16)), Some(day(2026, 12, 17))),
            (Some(day(2020, 1, 1)), None),
            (Some(day(2026, 12, 18)), None),
            (Some(day(2026, 2, 1)), Some(day(2026, 1, 1))),
            (None, Some(NaiveDate::MAX)),
            (None, Some(NaiveDate::MIN)),
        ] {
            assert!(
                matches!(range(from, to), Err(AppError::Validation(_))),
                "{from:?} {to:?}"
            );
        }
    }
}
