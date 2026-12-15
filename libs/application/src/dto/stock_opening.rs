use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        stock::{LotStatus, StockDocStatus},
        stock_opening::{
            LotCodeRef, StockOpeningDetail, StockOpeningLineRecord, StockOpeningRecord,
        },
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::stock_opening::{StockOpeningFilter, StockOpeningSort},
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
    purchasing::{ItemRefResponse, UserRefResponse, nullable},
    stock::{StockBinResponse, VendorLotRefResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct StockOpeningListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub item_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Option<SortParam<StockOpeningSort>>,
}

impl StockOpeningListQuery {
    pub fn into_filter(self) -> (StockOpeningFilter, PageRequest) {
        let newest = SortKey::new(StockOpeningSort::OpeningDate, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                StockOpeningSort::OpeningNumber,
                SortOrder::Desc,
            ));
        }
        (
            StockOpeningFilter {
                q: normalize_search(self.q),
                status: self.status,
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
pub struct OpeningLineRequest {
    pub item_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Uuid,
    pub qty: Decimal,
    #[validate(length(max = 50, message = "Mã lô tối đa 50 ký tự"))]
    pub lot_code: Option<String>,
    pub vendor_lot_id: Option<Uuid>,
    pub lot_status: Option<LotStatus>,
    pub unit_cost_vnd: Decimal,
    pub package_count: Option<i32>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateStockOpeningRequest {
    pub opening_date: Option<NaiveDate>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<OpeningLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateStockOpeningRequest {
    pub opening_date: Option<NaiveDate>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateOpeningLineRequest {
    pub storage_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    #[validate(length(max = 50, message = "Mã lô tối đa 50 ký tự"))]
    pub lot_code: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub vendor_lot_id: Option<Option<Uuid>>,
    pub lot_status: Option<LotStatus>,
    pub unit_cost_vnd: Option<Decimal>,
    #[serde(default, deserialize_with = "nullable")]
    pub package_count: Option<Option<i32>>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct StockOpeningResponse {
    pub id: Uuid,
    pub opening_number: String,
    pub opening_date: NaiveDate,
    pub status: StockDocStatus,
    pub notes: Option<String>,
    pub line_count: u64,
    pub total_value_vnd: Decimal,
    pub created_by: UserRefResponse,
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

impl From<StockOpeningRecord> for StockOpeningResponse {
    fn from(r: StockOpeningRecord) -> Self {
        Self {
            id: r.id,
            opening_number: r.opening_number,
            opening_date: r.opening_date,
            status: r.status,
            notes: r.notes,
            line_count: r.line_count,
            total_value_vnd: r.total_value_vnd.normalize(),
            created_by: r.created_by.into(),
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
pub struct LotCodeResponse {
    pub id: Uuid,
    pub lot_code: String,
}

impl From<LotCodeRef> for LotCodeResponse {
    fn from(l: LotCodeRef) -> Self {
        Self {
            id: l.id,
            lot_code: l.lot_code,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockOpeningLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub bin: StockBinResponse,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub lot_code: Option<String>,
    pub vendor_lot: Option<VendorLotRefResponse>,
    pub lot_status: LotStatus,
    pub unit_cost_vnd: Decimal,
    pub value_vnd: Decimal,
    pub lot: Option<LotCodeResponse>,
    pub package_count: Option<i32>,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<StockOpeningLineRecord> for StockOpeningLineResponse {
    fn from(r: StockOpeningLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            item: r.item.into(),
            bin: r.bin.into(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            qty: r.qty.normalize(),
            qty_base: r.qty_base.normalize(),
            lot_code: r.lot_code,
            vendor_lot: r.vendor_lot.map(Into::into),
            lot_status: r.lot_status,
            unit_cost_vnd: r.unit_cost_vnd.normalize(),
            value_vnd: r.value_vnd.normalize(),
            lot: r.lot.map(Into::into),
            package_count: r.package_count,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockOpeningDetailResponse {
    #[serde(flatten)]
    pub opening: StockOpeningResponse,
    pub lines: Vec<StockOpeningLineResponse>,
}

impl From<StockOpeningDetail> for StockOpeningDetailResponse {
    fn from(d: StockOpeningDetail) -> Self {
        Self {
            opening: d.opening.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_defaults_to_newest_date_then_number() {
        let q: StockOpeningListQuery = serde_json::from_value(json!({})).unwrap();
        let (filter, page) = q.into_filter();
        assert_eq!(
            filter.sort,
            [
                SortKey::new(StockOpeningSort::OpeningDate, SortOrder::Desc),
                SortKey::new(StockOpeningSort::OpeningNumber, SortOrder::Desc),
            ]
        );
        assert_eq!(page.page, 1);

        let q: StockOpeningListQuery =
            serde_json::from_value(json!({"q": "  ", "status": "POSTED"})).unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(filter.q, None);
        assert_eq!(filter.status, Some(StockDocStatus::Posted));
    }

    #[test]
    fn requests_reject_unknown_fields_and_parse_nullable_vendor_lot() {
        let line = json!({
            "item_id": Uuid::now_v7(), "storage_bin_id": Uuid::now_v7(), "uom_id": Uuid::now_v7(),
            "qty": "12.5", "unit_cost_vnd": 25000
        });
        let req: CreateStockOpeningRequest =
            serde_json::from_value(json!({"lines": [line]})).unwrap();
        assert_eq!(req.lines[0].lot_status, None);
        assert!(
            serde_json::from_value::<CreateStockOpeningRequest>(json!({"status": "POSTED"}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<UpdateOpeningLineRequest>(json!({"item_id": Uuid::now_v7()}))
                .is_err()
        );
        let patch: UpdateOpeningLineRequest =
            serde_json::from_value(json!({"vendor_lot_id": null})).unwrap();
        assert_eq!(patch.vendor_lot_id, Some(None));
        let patch: UpdateOpeningLineRequest = serde_json::from_value(json!({})).unwrap();
        assert_eq!(patch.vendor_lot_id, None);
    }
}
