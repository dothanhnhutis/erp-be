use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        customer::CustomerRef,
        item::ItemRef,
        purchase_order::UserRef,
        sales_order::SalesOrderRef,
        stock::{LotSummary, StockBinRef, StockDocStatus},
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReturnDecision {
    Pending,
    Accepted,
    Rejected,
}

impl ReturnDecision {
    pub const ALL: [ReturnDecision; 3] = [
        ReturnDecision::Pending,
        ReturnDecision::Accepted,
        ReturnDecision::Rejected,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ReturnDecision::Pending => "PENDING",
            ReturnDecision::Accepted => "ACCEPTED",
            ReturnDecision::Rejected => "REJECTED",
        }
    }
}

impl std::str::FromStr for ReturnDecision {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ReturnDecision::ALL
            .into_iter()
            .find(|v| v.as_str() == s)
            .ok_or_else(|| DomainError::InvalidReturnDecision(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRef {
    pub id: Uuid,
    pub issue_number: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerReturnRecord {
    pub id: Uuid,
    pub return_number: String,
    pub customer: CustomerRef,
    pub issue: IssueRef,
    pub sales_order: Option<SalesOrderRef>,
    pub returned_at: DateTime<Utc>,
    pub reason: String,
    pub notes: Option<String>,
    pub status: StockDocStatus,
    pub revision: i32,
    pub qc_pending_count: u64,
    pub line_count: u64,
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
pub struct CustomerReturnLineRecord {
    pub id: Uuid,
    pub line_no: i32,
    pub issue_line_id: Uuid,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub notes: Option<String>,
    pub decision: Option<ReturnDecision>,
    pub decided_by: Option<UserRef>,
    pub decided_at: Option<DateTime<Utc>>,
    pub decision_notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerReturnDetail {
    pub header: CustomerReturnRecord,
    pub lines: Vec<CustomerReturnLineRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnableLine {
    pub issue_line_id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub returned_qty_base: Decimal,
}

impl ReturnableLine {
    pub fn returnable_qty_base(&self) -> Decimal {
        (self.qty_base - self.returned_qty_base).max(Decimal::ZERO)
    }
}
