use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::entities::{
    item::ItemRef,
    purchase_order::UserRef,
    stock::{LotSummary, StockBinRef, StockDocStatus},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockTransferRecord {
    pub id: Uuid,
    pub transfer_number: String,
    pub transferred_at: DateTime<Utc>,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub status: StockDocStatus,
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
pub struct StockTransferLineRecord {
    pub id: Uuid,
    pub transfer_id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub from_bin: StockBinRef,
    pub to_bin: StockBinRef,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockTransferDetail {
    pub transfer: StockTransferRecord,
    pub lines: Vec<StockTransferLineRecord>,
}
