use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Serialize;
use uuid::Uuid;

use crate::entities::{item::ItemRef, purchase_order::UserRef, stock::PartialDate};

pub const SIGNER_COUNT: usize = 4;
pub const SIGNER_TITLES: [&str; SIGNER_COUNT] =
    ["Kế Toán", "Bộ Phận Kho", "P.Chất lượng", "Giám Đốc"];

pub type SignerNames = [String; SIGNER_COUNT];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NameSource {
    Coa,
    VendorItem,
    Item,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FirstQcResult {
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedLot {
    pub id: Uuid,
    pub lot_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialReceiptRow {
    pub receipt_id: Uuid,
    pub gr_number: String,
    pub received_on: NaiveDate,
    pub name: String,
    pub name_source: NameSource,
    pub item: ItemRef,
    pub lot: Option<ReceivedLot>,
    pub vendor_lot_id: Option<Uuid>,
    pub vendor_name: String,
    pub manufacturer: Option<String>,
    pub uom_code: String,
    pub vendor_lot_code: Option<String>,
    pub expiry: Option<PartialDate>,
    pub qty: Decimal,
    pub qc_result: Option<FirstQcResult>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportSigners {
    pub names: SignerNames,
    pub updated_by: Option<UserRef>,
    pub updated_at: Option<DateTime<Utc>>,
}
