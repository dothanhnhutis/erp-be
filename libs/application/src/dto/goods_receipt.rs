use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        goods_receipt::{
            GoodsReceiptDetail, GoodsReceiptLineRecord, GoodsReceiptRecord, GrSourceType,
            PoLineRef, ReceiptCheck, ReceiptCheckMethod, ReceivedLot,
        },
        purchase_order::PoReceiptRef,
        stock::{LotStatus, PartialDate, StockDocStatus},
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::goods_receipt::{GoodsReceiptFilter, GoodsReceiptSort},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::{
        SortParam, normalize_search, page_request, serialize_opt_dt_to_3millis, sort_keys,
    },
    purchasing::{ItemRefResponse, UserRefResponse, VendorRefResponse, nullable},
    stock::{CoaResponse, StockBinResponse, VendorLotRefResponse},
};

pub const MAX_PREFILL_ORDERS: usize = 50;

#[derive(Debug, Deserialize, Validate)]
pub struct GoodsReceiptListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub source_type: Option<GrSourceType>,
    pub vendor_id: Option<Uuid>,
    pub po_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Option<SortParam<GoodsReceiptSort>>,
}

impl GoodsReceiptListQuery {
    pub fn into_filter(self) -> (GoodsReceiptFilter, PageRequest) {
        let newest = SortKey::new(GoodsReceiptSort::ReceivedAt, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(GoodsReceiptSort::GrNumber, SortOrder::Desc));
        }
        (
            GoodsReceiptFilter {
                q: normalize_search(self.q),
                status: self.status,
                source_type: self.source_type,
                vendor_id: self.vendor_id,
                po_id: self.po_id,
                item_id: self.item_id,
                date_from: self.date_from,
                date_to: self.date_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct NewVendorLotRequest {
    #[validate(length(max = 100, message = "Số lô NCC tối đa 100 ký tự"))]
    pub vendor_lot_code: String,
    #[validate(length(max = 255, message = "Tên trên COA tối đa 255 ký tự"))]
    pub coa_name: Option<String>,
    #[validate(length(max = 255, message = "Tên nhà sản xuất tối đa 255 ký tự"))]
    pub manufacturer: Option<String>,
    #[validate(length(max = 100, message = "Xuất xứ tối đa 100 ký tự"))]
    pub origin: Option<String>,
    pub mfg_date: Option<PartialDate>,
    pub expiry_date: Option<PartialDate>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReceiptCheckRequest {
    pub method: Option<ReceiptCheckMethod>,
    pub matched: bool,
    #[validate(length(max = 500, message = "Ghi chú đối chiếu tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ReceiptCheckResponse {
    pub method: Option<ReceiptCheckMethod>,
    pub matched: bool,
    pub notes: Option<String>,
}

impl From<ReceiptCheck> for ReceiptCheckResponse {
    fn from(c: ReceiptCheck) -> Self {
        Self {
            method: c.method,
            matched: c.matched,
            notes: c.notes,
        }
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct GrLineRequest {
    pub po_line_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub received_qty: Decimal,
    pub invoice_qty: Option<Decimal>,
    pub storage_bin_id: Uuid,
    pub vendor_lot_id: Option<Uuid>,
    #[validate(nested)]
    pub new_vendor_lot: Option<NewVendorLotRequest>,
    pub unit_cost: Option<Decimal>,
    #[validate(range(min = 1, max = 100000, message = "Số thùng phải từ 1 đến 100000"))]
    pub package_count: Option<i32>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
    #[validate(length(max = 50, message = "Số phiếu giao hàng tối đa 50 ký tự"))]
    pub delivery_note_no: Option<String>,
    #[validate(nested)]
    pub check: Option<ReceiptCheckRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateGoodsReceiptRequest {
    pub source_type: GrSourceType,
    pub vendor_id: Option<Uuid>,
    #[validate(length(max = 255, message = "Tên người bán tối đa 255 ký tự"))]
    pub seller_name: Option<String>,
    #[serde(default)]
    pub po_ids: Vec<Uuid>,
    pub location_id: Option<Uuid>,
    #[serde(default)]
    pub receiving_bin_ids: Vec<Uuid>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    #[validate(length(max = 50, message = "Số hoá đơn tối đa 50 ký tự"))]
    pub invoice_no: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    #[validate(length(max = 50, message = "Số phiếu giao hàng tối đa 50 ký tự"))]
    pub delivery_note_no: Option<String>,
    pub received_at: Option<DateTime<Utc>>,
    pub extra_cost: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú chi phí mua tối đa 500 ký tự"))]
    pub extra_cost_notes: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<GrLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateGoodsReceiptRequest {
    #[validate(length(max = 255, message = "Tên người bán tối đa 255 ký tự"))]
    pub seller_name: Option<String>,
    #[validate(length(max = 50, message = "Số hoá đơn tối đa 50 ký tự"))]
    pub invoice_no: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub invoice_date: Option<Option<NaiveDate>>,
    #[validate(length(max = 50, message = "Số phiếu giao hàng tối đa 50 ký tự"))]
    pub delivery_note_no: Option<String>,
    pub received_at: Option<DateTime<Utc>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub extra_cost: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú chi phí mua tối đa 500 ký tự"))]
    pub extra_cost_notes: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateGrLineRequest {
    pub storage_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub received_qty: Option<Decimal>,
    pub invoice_qty: Option<Decimal>,
    #[serde(default, deserialize_with = "nullable")]
    pub vendor_lot_id: Option<Option<Uuid>>,
    #[validate(nested)]
    pub new_vendor_lot: Option<NewVendorLotRequest>,
    pub unit_cost: Option<Decimal>,
    #[serde(default, deserialize_with = "nullable")]
    pub package_count: Option<Option<i32>>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
    #[validate(length(max = 50, message = "Số phiếu giao hàng tối đa 50 ký tự"))]
    pub delivery_note_no: Option<String>,
    #[validate(nested)]
    pub check: Option<ReceiptCheckRequest>,
}

#[derive(Debug, Serialize)]
pub struct GoodsReceiptResponse {
    pub id: Uuid,
    pub gr_number: String,
    pub source_type: GrSourceType,
    pub vendor: Option<VendorRefResponse>,
    pub seller_name: Option<String>,
    pub invoice_no: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub invoice_file: Option<CoaResponse>,
    pub delivery_note_no: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
    pub received_by: UserRefResponse,
    pub status: StockDocStatus,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub extra_cost: Decimal,
    pub extra_cost_notes: Option<String>,
    pub notes: Option<String>,
    pub line_count: u64,
    pub goods_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub po_numbers: Vec<String>,
    pub posted_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<GoodsReceiptRecord> for GoodsReceiptResponse {
    fn from(r: GoodsReceiptRecord) -> Self {
        Self {
            id: r.id,
            gr_number: r.gr_number,
            source_type: r.source_type,
            vendor: r.vendor.map(Into::into),
            seller_name: r.seller_name,
            invoice_no: r.invoice_no,
            invoice_date: r.invoice_date,
            invoice_file: r.invoice_file.map(Into::into),
            delivery_note_no: r.delivery_note_no,
            received_at: r.received_at,
            received_by: r.received_by.into(),
            status: r.status,
            currency: r.currency,
            exchange_rate: r.exchange_rate.normalize(),
            extra_cost: r.extra_cost.normalize(),
            extra_cost_notes: r.extra_cost_notes,
            notes: r.notes,
            line_count: r.line_count,
            goods_amount: r.goods_amount.normalize(),
            total_amount_vnd: r.total_amount_vnd.normalize(),
            po_numbers: r.po_numbers,
            posted_by: r.posted_by.map(Into::into),
            posted_at: r.posted_at,
            cancelled_by: r.cancelled_by.map(Into::into),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct PoLineRefResponse {
    pub id: Uuid,
    pub po_id: Uuid,
    pub po_number: String,
    pub line_no: i32,
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    pub received_qty_base: Decimal,
    pub unit_price: Decimal,
}

impl From<PoLineRef> for PoLineRefResponse {
    fn from(p: PoLineRef) -> Self {
        Self {
            id: p.id,
            po_id: p.po_id,
            po_number: p.po_number,
            line_no: p.line_no,
            ordered_qty: p.ordered_qty.normalize(),
            ordered_qty_base: p.ordered_qty_base.normalize(),
            received_qty_base: p.received_qty_base.normalize(),
            unit_price: p.unit_price.normalize(),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ReceivedLotResponse {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
    pub unit_cost_vnd: Decimal,
}

impl From<ReceivedLot> for ReceivedLotResponse {
    fn from(l: ReceivedLot) -> Self {
        Self {
            id: l.id,
            lot_code: l.lot_code,
            status: l.status,
            unit_cost_vnd: l.unit_cost_vnd.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct GoodsReceiptLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub po_line: Option<PoLineRefResponse>,
    pub item: ItemRefResponse,
    pub vendor_item_code: Option<String>,
    pub vendor_item_name: Option<String>,
    pub requires_qc: bool,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub received_qty: Decimal,
    pub received_qty_base: Decimal,
    pub invoice_qty: Decimal,
    pub invoice_qty_base: Decimal,
    pub diff_qty: Decimal,
    pub bin: StockBinResponse,
    pub vendor_lot: Option<VendorLotRefResponse>,
    pub unit_cost: Decimal,
    pub line_amount: Decimal,
    pub allocated_cost: Decimal,
    pub exchange_rate: Decimal,
    pub line_amount_vnd: Decimal,
    pub package_count: Option<i32>,
    pub lot: Option<ReceivedLotResponse>,
    pub check: ReceiptCheckResponse,
    pub delivery_note_no: Option<String>,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<GoodsReceiptLineRecord> for GoodsReceiptLineResponse {
    fn from(r: GoodsReceiptLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            po_line: r.po_line.map(Into::into),
            item: r.item.into(),
            vendor_item_code: r.vendor_item_code,
            vendor_item_name: r.vendor_item_name,
            requires_qc: r.requires_qc,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            received_qty: r.received_qty.normalize(),
            received_qty_base: r.received_qty_base.normalize(),
            invoice_qty: r.invoice_qty.normalize(),
            invoice_qty_base: r.invoice_qty_base.normalize(),
            diff_qty: (r.received_qty - r.invoice_qty).normalize(),
            bin: r.bin.into(),
            vendor_lot: r.vendor_lot.map(Into::into),
            unit_cost: r.unit_cost.normalize(),
            line_amount: r.line_amount.normalize(),
            allocated_cost: r.allocated_cost.normalize(),
            exchange_rate: r.exchange_rate.normalize(),
            line_amount_vnd: (r.line_amount * r.exchange_rate).round_dp(2).normalize(),
            package_count: r.package_count,
            lot: r.lot.map(Into::into),
            check: r.check.into(),
            delivery_note_no: r.delivery_note_no,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct GoodsReceiptDetailResponse {
    #[serde(flatten)]
    pub receipt: GoodsReceiptResponse,
    pub lines: Vec<GoodsReceiptLineResponse>,
}

impl From<GoodsReceiptDetail> for GoodsReceiptDetailResponse {
    fn from(d: GoodsReceiptDetail) -> Self {
        Self {
            receipt: d.receipt.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct PoReceiptResponse {
    pub id: Uuid,
    pub gr_number: String,
    pub status: StockDocStatus,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub posted_at: Option<DateTime<Utc>>,
}

impl From<PoReceiptRef> for PoReceiptResponse {
    fn from(r: PoReceiptRef) -> Self {
        Self {
            id: r.id,
            gr_number: r.gr_number,
            status: r.status,
            received_at: r.received_at,
            posted_at: r.posted_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_defaults_to_newest_receipt_then_number() {
        let q: GoodsReceiptListQuery = serde_json::from_value(json!({})).unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(
            filter.sort,
            [
                SortKey::new(GoodsReceiptSort::ReceivedAt, SortOrder::Desc),
                SortKey::new(GoodsReceiptSort::GrNumber, SortOrder::Desc),
            ]
        );
        let q: GoodsReceiptListQuery = serde_json::from_value(
            json!({"source_type": "DIRECT", "status": "DRAFT", "sort": "vendor_code", "q": " gr "}),
        )
        .unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(filter.source_type, Some(GrSourceType::Direct));
        assert_eq!(filter.status, Some(StockDocStatus::Draft));
        assert_eq!(
            filter.sort,
            [SortKey::new(GoodsReceiptSort::VendorCode, SortOrder::Asc)]
        );
        assert_eq!(filter.q.as_deref(), Some("gr"));
    }

    #[test]
    fn requests_reject_unknown_fields_and_parse_nullables() {
        let req: CreateGoodsReceiptRequest = serde_json::from_value(json!({
            "source_type": "PURCHASE_ORDER", "vendor_id": Uuid::now_v7(),
            "po_ids": [Uuid::now_v7()], "location_id": Uuid::now_v7(),
            "received_at": "2026-11-29T03:15:00Z"
        }))
        .unwrap();
        assert!(req.lines.is_empty());
        assert_eq!(req.po_ids.len(), 1);
        for body in [
            json!({"status": "POSTED"}),
            json!({"vendor_id": Uuid::now_v7()}),
        ] {
            assert!(serde_json::from_value::<UpdateGoodsReceiptRequest>(body).is_err());
        }
        assert!(
            serde_json::from_value::<UpdateGrLineRequest>(json!({"po_line_id": Uuid::now_v7()}))
                .is_err()
        );
        let patch: UpdateGrLineRequest =
            serde_json::from_value(json!({"vendor_lot_id": null, "package_count": null})).unwrap();
        assert_eq!(patch.vendor_lot_id, Some(None));
        assert_eq!(patch.package_count, Some(None));
        let patch: UpdateGoodsReceiptRequest =
            serde_json::from_value(json!({"invoice_date": null})).unwrap();
        assert_eq!(patch.invoice_date, Some(None));
        let line: GrLineRequest = serde_json::from_value(json!({
            "item_id": Uuid::now_v7(), "uom_id": Uuid::now_v7(), "received_qty": "2.5",
            "storage_bin_id": Uuid::now_v7(), "unit_cost": 1000, "package_count": 0,
            "new_vendor_lot": {"vendor_lot_code": "B-1", "expiry_date": "2028-01"}
        }))
        .unwrap();
        assert!(line.validate().is_err(), "số thùng 0");
    }
}
