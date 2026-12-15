use std::{fmt, str::FromStr};

use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::{
    entities::{purchase_order::UserRef, stock::StockDocKind},
    errors::DomainError,
};

const MIN_YEAR: i32 = 2000;
const MAX_YEAR: i32 = 2999;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PeriodMonth(NaiveDate);

impl PeriodMonth {
    pub fn new(year: i32, month: u32) -> Option<Self> {
        if !(MIN_YEAR..=MAX_YEAR).contains(&year) {
            return None;
        }
        NaiveDate::from_ymd_opt(year, month, 1).map(Self)
    }

    pub fn of(date: NaiveDate) -> Self {
        Self(date.with_day(1).expect("ngày 01 luôn hợp lệ"))
    }

    pub fn first_day(self) -> NaiveDate {
        self.0
    }

    pub fn next(self) -> Self {
        Self(self.0 + Months::new(1))
    }

    pub fn prev(self) -> Self {
        Self(self.0 - Months::new(1))
    }

    pub fn label(self) -> String {
        self.0.format("%m/%Y").to_string()
    }
}

impl fmt::Display for PeriodMonth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.format("%Y-%m"))
    }
}

impl FromStr for PeriodMonth {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || DomainError::InvalidPeriodMonth(s.to_owned());
        let (y, m) = s.split_once('-').ok_or_else(invalid)?;
        if y.len() != 4 || m.len() != 2 || !(y.bytes().chain(m.bytes())).all(|b| b.is_ascii_digit())
        {
            return Err(invalid());
        }
        let (year, month) = (
            y.parse().map_err(|_| invalid())?,
            m.parse().map_err(|_| invalid())?,
        );
        Self::new(year, month).ok_or_else(invalid)
    }
}

impl Serialize for PeriodMonth {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PeriodMonth {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PeriodStatus {
    Open,
    Closed,
}

impl PeriodStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PeriodStatus::Open => "OPEN",
            PeriodStatus::Closed => "CLOSED",
        }
    }
}

impl FromStr for PeriodStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "OPEN" => Ok(PeriodStatus::Open),
            "CLOSED" => Ok(PeriodStatus::Closed),
            other => Err(DomainError::InvalidPeriodStatus(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PeriodAction {
    Close,
    Reopen,
}

impl PeriodAction {
    pub fn as_str(self) -> &'static str {
        match self {
            PeriodAction::Close => "CLOSE",
            PeriodAction::Reopen => "REOPEN",
        }
    }
}

impl FromStr for PeriodAction {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "CLOSE" => Ok(PeriodAction::Close),
            "REOPEN" => Ok(PeriodAction::Reopen),
            other => Err(DomainError::InvalidPeriodAction(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InventoryPeriodRecord {
    pub period: PeriodMonth,
    pub status: PeriodStatus,
    pub closed_at: DateTime<Utc>,
    pub closed_by: UserRef,
    pub reopened_at: Option<DateTime<Utc>>,
    pub reopened_by: Option<UserRef>,
    pub reopen_reason: Option<String>,
    pub balance_count: u64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodEventRecord {
    pub id: Uuid,
    pub action: PeriodAction,
    pub reason: Option<String>,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountingCount {
    pub id: Uuid,
    pub count_number: String,
    pub started_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftDocument {
    pub kind: StockDocKind,
    pub id: Uuid,
    pub number: String,
    pub doc_date: NaiveDate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeriodState {
    pub latest_closed: Option<PeriodMonth>,
    pub first_movement: Option<PeriodMonth>,
    pub current: PeriodMonth,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseBlocker {
    AlreadyClosed,
    NotEnded,
    NoMovements,
    OutOfOrder { expected: PeriodMonth },
    Counting(Vec<CountingCount>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReopenBlocker {
    NotClosed,
    NotLatest { latest: PeriodMonth },
}

impl PeriodState {
    pub fn next_to_close(&self) -> Option<PeriodMonth> {
        self.latest_closed
            .map(PeriodMonth::next)
            .or(self.first_movement)
    }

    pub fn is_closed(&self, period: PeriodMonth) -> bool {
        self.latest_closed.is_some_and(|c| period <= c)
    }

    pub fn close_blocker(
        &self,
        period: PeriodMonth,
        counting: &[CountingCount],
    ) -> Option<CloseBlocker> {
        if self.is_closed(period) {
            return Some(CloseBlocker::AlreadyClosed);
        }
        if period >= self.current {
            return Some(CloseBlocker::NotEnded);
        }
        match self.next_to_close() {
            None => return Some(CloseBlocker::NoMovements),
            Some(expected) if expected != period => {
                return Some(CloseBlocker::OutOfOrder { expected });
            }
            Some(_) => {}
        }
        (!counting.is_empty()).then(|| CloseBlocker::Counting(counting.to_vec()))
    }

    pub fn reopen_blocker(&self, period: PeriodMonth) -> Option<ReopenBlocker> {
        match self.latest_closed {
            Some(latest) if latest == period => None,
            Some(latest) if period < latest => Some(ReopenBlocker::NotLatest { latest }),
            _ => Some(ReopenBlocker::NotClosed),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InventoryPeriodList {
    pub items: Vec<InventoryPeriodRecord>,
    pub state: PeriodState,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InventoryPeriodDetail {
    pub period: PeriodMonth,
    pub record: Option<InventoryPeriodRecord>,
    pub events: Vec<PeriodEventRecord>,
    pub state: PeriodState,
    pub counting: Vec<CountingCount>,
    pub drafts: Vec<DraftDocument>,
    pub draft_count: u64,
}

impl InventoryPeriodDetail {
    pub fn status(&self) -> PeriodStatus {
        if self.state.is_closed(self.period) {
            PeriodStatus::Closed
        } else {
            PeriodStatus::Open
        }
    }

    pub fn close_blocker(&self) -> Option<CloseBlocker> {
        self.state.close_blocker(self.period, &self.counting)
    }

    pub fn reopen_blocker(&self) -> Option<ReopenBlocker> {
        self.state.reopen_blocker(self.period)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(s: &str) -> PeriodMonth {
        s.parse().unwrap()
    }

    fn state(latest: Option<&str>, first: Option<&str>, current: &str) -> PeriodState {
        PeriodState {
            latest_closed: latest.map(m),
            first_movement: first.map(m),
            current: m(current),
        }
    }

    #[test]
    fn parses_and_formats_year_month() {
        let p = m("2026-11");
        assert_eq!(p.to_string(), "2026-11");
        assert_eq!(p.label(), "11/2026");
        assert_eq!(p.first_day(), NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
        assert_eq!(p.next(), m("2026-12"));
        assert_eq!(p.next().next(), m("2027-01"));
        assert_eq!(m("2027-01").prev(), m("2026-12"));
        assert_eq!(
            PeriodMonth::of(NaiveDate::from_ymd_opt(2026, 2, 28).unwrap()),
            m("2026-02")
        );
        for bad in [
            "2026-13",
            "2026-00",
            "2026-1",
            "26-11",
            "2026/11",
            "2026-11-01",
            "1999-12",
            "+202-11",
            "",
        ] {
            assert!(bad.parse::<PeriodMonth>().is_err(), "{bad}");
        }
        assert_eq!(serde_json::to_value(p).unwrap(), "2026-11");
        assert_eq!(
            serde_json::from_value::<PeriodMonth>(serde_json::json!("2026-11")).unwrap(),
            p
        );
        for s in [PeriodStatus::Open, PeriodStatus::Closed] {
            assert_eq!(PeriodStatus::from_str(s.as_str()).unwrap(), s);
        }
        for a in [PeriodAction::Close, PeriodAction::Reopen] {
            assert_eq!(PeriodAction::from_str(a.as_str()).unwrap(), a);
        }
    }

    #[test]
    fn closes_in_order_starting_at_first_movement() {
        let s = state(None, Some("2026-09"), "2026-12");
        assert_eq!(s.next_to_close(), Some(m("2026-09")));
        assert_eq!(s.close_blocker(m("2026-09"), &[]), None);
        assert_eq!(
            s.close_blocker(m("2026-10"), &[]),
            Some(CloseBlocker::OutOfOrder {
                expected: m("2026-09")
            })
        );
        assert_eq!(
            s.close_blocker(m("2026-08"), &[]),
            Some(CloseBlocker::OutOfOrder {
                expected: m("2026-09")
            })
        );
        assert_eq!(
            s.close_blocker(m("2026-12"), &[]),
            Some(CloseBlocker::NotEnded)
        );
        assert_eq!(
            s.close_blocker(m("2027-01"), &[]),
            Some(CloseBlocker::NotEnded)
        );
        assert_eq!(
            state(None, None, "2026-12").close_blocker(m("2026-11"), &[]),
            Some(CloseBlocker::NoMovements)
        );

        let s = state(Some("2026-10"), Some("2026-09"), "2026-12");
        assert!(s.is_closed(m("2026-09")) && s.is_closed(m("2026-01")));
        assert!(!s.is_closed(m("2026-11")));
        assert_eq!(
            s.close_blocker(m("2026-10"), &[]),
            Some(CloseBlocker::AlreadyClosed)
        );
        assert_eq!(s.close_blocker(m("2026-11"), &[]), None);
        let counting = vec![CountingCount {
            id: Uuid::nil(),
            count_number: "SC2611-0001".into(),
            started_at: Utc::now(),
        }];
        assert_eq!(
            s.close_blocker(m("2026-11"), &counting),
            Some(CloseBlocker::Counting(counting.clone()))
        );
        let s = state(Some("2026-11"), Some("2026-09"), "2026-12");
        assert_eq!(
            s.close_blocker(m("2026-12"), &[]),
            Some(CloseBlocker::NotEnded)
        );
    }

    #[test]
    fn reopens_only_the_latest_closed_period() {
        let s = state(Some("2026-10"), Some("2026-09"), "2026-12");
        assert_eq!(s.reopen_blocker(m("2026-10")), None);
        assert_eq!(
            s.reopen_blocker(m("2026-09")),
            Some(ReopenBlocker::NotLatest {
                latest: m("2026-10")
            })
        );
        assert_eq!(
            s.reopen_blocker(m("2026-11")),
            Some(ReopenBlocker::NotClosed)
        );
        assert_eq!(
            state(None, Some("2026-09"), "2026-12").reopen_blocker(m("2026-09")),
            Some(ReopenBlocker::NotClosed)
        );
    }
}
