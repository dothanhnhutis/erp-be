use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        purchase_order::UserRef,
        stock::{LotSummary, StockBinRef},
        warehouse::ParentRef,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CountStatus {
    Draft,
    Counting,
    Posted,
    Cancelled,
}

impl CountStatus {
    pub const ALL: [CountStatus; 4] = [
        CountStatus::Draft,
        CountStatus::Counting,
        CountStatus::Posted,
        CountStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CountStatus::Draft => "DRAFT",
            CountStatus::Counting => "COUNTING",
            CountStatus::Posted => "POSTED",
            CountStatus::Cancelled => "CANCELLED",
        }
    }
}

impl std::str::FromStr for CountStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        CountStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidCountStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountRecord {
    pub id: Uuid,
    pub count_number: String,
    pub location: ParentRef,
    pub zone: Option<ParentRef>,
    pub bin: Option<ParentRef>,
    pub status: CountStatus,
    pub started_at: Option<DateTime<Utc>>,
    pub started_by: Option<UserRef>,
    pub notes: Option<String>,
    pub line_count: u64,
    pub counted_line_count: u64,
    pub created_by: UserRef,
    pub posted_by: Option<UserRef>,
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountLineRecord {
    pub id: Uuid,
    pub count_id: Uuid,
    pub line_no: i32,
    pub revision: i32,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub system_qty_base: Decimal,
    pub counted_qty_base: Option<Decimal>,
    pub diff_qty_base: Option<Decimal>,
    pub counted_at: Option<DateTime<Utc>>,
    pub counted_by: Option<UserRef>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountDetail {
    pub count: StockCountRecord,
    pub lines: Vec<StockCountLineRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountScan {
    pub detail: StockCountDetail,
    pub line_id: Uuid,
    pub line_no: i32,
    pub package_code: String,
    pub qty_base: Decimal,
    pub counted_qty_base: Decimal,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_round_trips() {
        for s in CountStatus::ALL {
            assert_eq!(s.as_str().parse::<CountStatus>().unwrap(), s);
        }
        assert!("OPEN".parse::<CountStatus>().is_err());
    }
}
