use chrono::{DateTime, NaiveDate, Utc};
use domain::entities::{
    inventory_period::PeriodMonth,
    material_receipt::{
        FirstQcResult, MaterialReceiptRow, NameSource, ReportSigners, SIGNER_TITLES, SignerNames,
    },
    stock::PartialDate,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    pagination::serialize_opt_dt_to_3millis,
    purchasing::{ItemRefResponse, UserRefResponse},
};

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct MaterialReceiptQuery {
    pub month: PeriodMonth,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct SaveSignersRequest {
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SignerResponse {
    pub position: usize,
    pub title: &'static str,
    pub name: String,
}

pub fn signer_list(names: SignerNames) -> Vec<SignerResponse> {
    (1..)
        .zip(SIGNER_TITLES)
        .zip(names)
        .map(|((position, title), name)| SignerResponse {
            position,
            title,
            name,
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub struct SignersResponse {
    pub signers: Vec<SignerResponse>,
    pub updated_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub updated_at: Option<DateTime<Utc>>,
}

impl From<ReportSigners> for SignersResponse {
    fn from(s: ReportSigners) -> Self {
        Self {
            signers: signer_list(s.names),
            updated_by: s.updated_by.map(Into::into),
            updated_at: s.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ReceiptRefResponse {
    pub id: Uuid,
    pub gr_number: String,
}

#[derive(Debug, Serialize)]
pub struct ReceivedLotResponse {
    pub id: Uuid,
    pub lot_code: String,
}

#[derive(Debug, Serialize)]
pub struct MaterialReceiptRowResponse {
    pub line_no: usize,
    pub receipt: ReceiptRefResponse,
    pub received_on: NaiveDate,
    pub name: String,
    pub name_source: NameSource,
    pub item: ItemRefResponse,
    pub lot: Option<ReceivedLotResponse>,
    pub vendor_lot_id: Option<Uuid>,
    pub vendor_name: String,
    pub manufacturer: Option<String>,
    pub uom_code: String,
    pub vendor_lot_code: Option<String>,
    pub expiry_date: Option<PartialDate>,
    pub qty: Decimal,
    pub qc_result: Option<FirstQcResult>,
}

impl From<(usize, MaterialReceiptRow)> for MaterialReceiptRowResponse {
    fn from((line_no, r): (usize, MaterialReceiptRow)) -> Self {
        Self {
            line_no,
            receipt: ReceiptRefResponse {
                id: r.receipt_id,
                gr_number: r.gr_number,
            },
            received_on: r.received_on,
            name: r.name,
            name_source: r.name_source,
            item: r.item.into(),
            lot: r.lot.map(|l| ReceivedLotResponse {
                id: l.id,
                lot_code: l.lot_code,
            }),
            vendor_lot_id: r.vendor_lot_id,
            vendor_name: r.vendor_name,
            manufacturer: r.manufacturer,
            uom_code: r.uom_code,
            vendor_lot_code: r.vendor_lot_code,
            expiry_date: r.expiry,
            qty: r.qty,
            qc_result: r.qc_result,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct MaterialReceiptReportResponse {
    pub month: PeriodMonth,
    pub rows: Vec<MaterialReceiptRowResponse>,
    pub signers: Vec<SignerResponse>,
}
