use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        delivery::{DeliveryBrief, DeliveryStatus},
        stock::StockDocStatus,
        stock_issue::{
            ExpiredUse, IssueType, LineSubstitute, PickedLot, StockIssueDetail,
            StockIssueLineRecord, StockIssueRecord,
        },
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::stock_issue::{PickOutcome, StockIssueFilter, StockIssueSort},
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
    production::ProductionOrderRefResponse,
    purchasing::{ItemRefResponse, UserRefResponse, VendorRefResponse, nullable},
    sales::{CustomerRefResponse, SalesOrderRefResponse},
    stock::{LotSummaryResponse, StockBinResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct StockIssueListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub issue_type: Option<IssueType>,
    pub vendor_id: Option<Uuid>,
    pub production_order_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub sales_order_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub delivery_status: Option<DeliveryStatus>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Option<SortParam<StockIssueSort>>,
}

impl StockIssueListQuery {
    pub fn into_filter(self) -> (StockIssueFilter, PageRequest) {
        let newest = SortKey::new(StockIssueSort::IssuedAt, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(StockIssueSort::IssueNumber, SortOrder::Desc));
        }
        (
            StockIssueFilter {
                q: normalize_search(self.q),
                status: self.status,
                issue_type: self.issue_type,
                vendor_id: self.vendor_id,
                production_order_id: self.production_order_id,
                customer_id: self.customer_id,
                sales_order_id: self.sales_order_id,
                item_id: self.item_id,
                lot_id: self.lot_id,
                location_id: self.location_id,
                delivery_status: self.delivery_status,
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
pub struct SubstituteRequest {
    pub for_qty_base: Decimal,
    #[validate(length(max = 500, message = "Lý do thay thế tối đa 500 ký tự"))]
    pub reason: String,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct IssueLineRequest {
    pub item_id: Uuid,
    pub lot_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub material_id: Option<Uuid>,
    pub sales_order_line_id: Option<Uuid>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
    #[validate(nested)]
    pub substitute: Option<SubstituteRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateStockIssueRequest {
    pub issue_type: IssueType,
    pub production_order_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
    pub customer_id: Option<Uuid>,
    pub sales_order_id: Option<Uuid>,
    #[validate(length(max = 500, message = "Địa chỉ giao tối đa 500 ký tự"))]
    pub ship_address: Option<String>,
    #[validate(length(max = 255, message = "Bên nhận tối đa 255 ký tự"))]
    pub counterparty: Option<String>,
    pub issued_at: Option<DateTime<Utc>>,
    #[validate(length(max = 255, message = "Lý do xuất tối đa 255 ký tự"))]
    pub reason: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<IssueLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateStockIssueRequest {
    #[serde(default, deserialize_with = "nullable")]
    pub vendor_id: Option<Option<Uuid>>,
    pub customer_id: Option<Uuid>,
    #[validate(length(max = 500, message = "Địa chỉ giao tối đa 500 ký tự"))]
    pub ship_address: Option<String>,
    #[validate(length(max = 255, message = "Bên nhận tối đa 255 ký tự"))]
    pub counterparty: Option<String>,
    pub issued_at: Option<DateTime<Utc>>,
    #[validate(length(max = 255, message = "Lý do xuất tối đa 255 ký tự"))]
    pub reason: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateIssueLineRequest {
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
    pub substitute_for_qty: Option<Decimal>,
    #[validate(length(max = 500, message = "Lý do thay thế tối đa 500 ký tự"))]
    pub substitute_reason: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AddIssueLinesRequest {
    #[validate(nested)]
    pub lines: Vec<IssueLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct WeighIssueLineRequest {
    pub qty: Decimal,
    pub uom_id: Option<Uuid>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AllowExpiredLineRequest {
    #[validate(length(max = 500, message = "Lý do tối đa 500 ký tự"))]
    pub reason: String,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PickSuggestionRequest {
    pub issue_type: IssueType,
    pub production_order_id: Option<Uuid>,
    pub issued_at: Option<DateTime<Utc>>,
    #[validate(nested)]
    pub lines: Vec<IssueLineRequest>,
}

#[derive(Debug, Serialize)]
pub struct StockIssueResponse {
    pub id: Uuid,
    pub issue_number: String,
    pub issue_type: IssueType,
    pub production_order: Option<ProductionOrderRefResponse>,
    pub vendor: Option<VendorRefResponse>,
    pub customer: Option<CustomerRefResponse>,
    pub sales_order: Option<SalesOrderRefResponse>,
    pub ship_address: Option<String>,
    pub counterparty: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub issued_at: DateTime<Utc>,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub status: StockDocStatus,
    pub line_count: u64,
    pub created_by: UserRefResponse,
    pub posted_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub delivery: Option<DeliveryBriefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub weighing_closed_at: Option<DateTime<Utc>>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct DeliveryBriefResponse {
    pub status: DeliveryStatus,
    pub receiver_name: Option<String>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub confirmed_at: Option<DateTime<Utc>>,
}

impl From<DeliveryBrief> for DeliveryBriefResponse {
    fn from(d: DeliveryBrief) -> Self {
        Self {
            status: d.status,
            receiver_name: d.receiver_name,
            confirmed_at: d.confirmed_at,
        }
    }
}

impl From<StockIssueRecord> for StockIssueResponse {
    fn from(r: StockIssueRecord) -> Self {
        Self {
            id: r.id,
            issue_number: r.issue_number,
            issue_type: r.issue_type,
            production_order: r.production_order.map(Into::into),
            vendor: r.vendor.map(Into::into),
            customer: r.customer.map(Into::into),
            sales_order: r.sales_order.map(Into::into),
            ship_address: r.ship_address,
            counterparty: r.counterparty,
            issued_at: r.issued_at,
            reason: r.reason,
            notes: r.notes,
            status: r.status,
            line_count: r.line_count,
            created_by: r.created_by.into(),
            posted_by: r.posted_by.map(Into::into),
            posted_at: r.posted_at,
            cancelled_by: r.cancelled_by.map(Into::into),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            delivery: r.delivery.map(Into::into),
            weighing_closed_at: r.weighing_closed_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ExpiredUseResponse {
    pub reason: String,
    pub expiry_date: Option<NaiveDate>,
    pub allowed_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub allowed_at: DateTime<Utc>,
}

impl From<ExpiredUse> for ExpiredUseResponse {
    fn from(e: ExpiredUse) -> Self {
        Self {
            reason: e.reason,
            expiry_date: e.expiry_date,
            allowed_by: e.allowed_by.into(),
            allowed_at: e.allowed_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LineSubstituteResponse {
    pub for_item_code: String,
    pub for_item_name: String,
    pub for_uom_code: String,
    pub for_qty_base: Decimal,
    pub reason: String,
    pub allowed_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub allowed_at: Option<DateTime<Utc>>,
}

impl From<LineSubstitute> for LineSubstituteResponse {
    fn from(s: LineSubstitute) -> Self {
        Self {
            for_item_code: s.for_item_code,
            for_item_name: s.for_item_name,
            for_uom_code: s.for_uom_code,
            for_qty_base: s.for_qty_base.normalize(),
            reason: s.reason,
            allowed_by: s.allowed_by.map(Into::into),
            allowed_at: s.allowed_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockIssueLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub planned_qty: Decimal,
    pub material_id: Option<Uuid>,
    pub sales_order_line_id: Option<Uuid>,
    pub weighed_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub weighed_at: Option<DateTime<Utc>>,
    pub verified_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub verified_at: Option<DateTime<Utc>>,
    pub expired_use: Option<ExpiredUseResponse>,
    pub needs_expired_use: bool,
    pub substitute: Option<LineSubstituteResponse>,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<StockIssueLineRecord> for StockIssueLineResponse {
    fn from(r: StockIssueLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            item: r.item.into(),
            lot: r.lot.into(),
            bin: r.bin.into(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            qty: r.qty.normalize(),
            qty_base: r.qty_base.normalize(),
            planned_qty: r.planned_qty.normalize(),
            material_id: r.material_id,
            sales_order_line_id: r.sales_order_line_id,
            weighed_by: r.weighed_by.map(Into::into),
            weighed_at: r.weighed_at,
            verified_by: r.verified_by.map(Into::into),
            verified_at: r.verified_at,
            expired_use: r.expired_use.map(Into::into),
            needs_expired_use: r.needs_expired_use,
            substitute: r.substitute.map(Into::into),
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockIssueDetailResponse {
    #[serde(flatten)]
    pub issue: StockIssueResponse,
    pub lines: Vec<StockIssueLineResponse>,
}

impl From<StockIssueDetail> for StockIssueDetailResponse {
    fn from(d: StockIssueDetail) -> Self {
        Self {
            issue: d.issue.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PickedLotResponse {
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub available_qty_base: Decimal,
}

impl From<PickedLot> for PickedLotResponse {
    fn from(p: PickedLot) -> Self {
        Self {
            lot: p.lot.into(),
            bin: p.bin.into(),
            uom_id: p.uom_id,
            uom_code: p.uom_code,
            qty: p.qty.normalize(),
            qty_base: p.qty_base.normalize(),
            available_qty_base: p.available_qty_base.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PickSuggestionResponse {
    pub line: usize,
    pub sales_order_line_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemRefResponse>,
    pub requested_qty_base: Option<Decimal>,
    pub picks: Vec<PickedLotResponse>,
    pub short_qty_base: Option<Decimal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PickSuggestionResponse {
    pub fn found(line: usize, sales_order_line_id: Option<Uuid>, o: PickOutcome) -> Self {
        Self {
            line,
            sales_order_line_id,
            item: Some(o.item.into()),
            requested_qty_base: Some(o.requested_qty_base.normalize()),
            picks: o.picks.into_iter().map(Into::into).collect(),
            short_qty_base: Some(o.short_qty_base.normalize()),
            error: None,
        }
    }

    pub fn rejected(line: usize, sales_order_line_id: Option<Uuid>, error: String) -> Self {
        Self {
            line,
            sales_order_line_id,
            item: None,
            requested_qty_base: None,
            picks: Vec::new(),
            short_qty_base: None,
            error: Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_defaults_to_newest_then_number() {
        let q: StockIssueListQuery =
            serde_json::from_value(json!({"issue_type": "RETURN_VENDOR"})).unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(filter.issue_type, Some(IssueType::ReturnVendor));
        assert_eq!(
            filter.sort,
            [
                SortKey::new(StockIssueSort::IssuedAt, SortOrder::Desc),
                SortKey::new(StockIssueSort::IssueNumber, SortOrder::Desc),
            ]
        );
    }

    #[test]
    fn requests_parse_and_reject_unknown_fields() {
        let req: CreateStockIssueRequest = serde_json::from_value(json!({
            "issue_type": "SALE",
            "lines": [{"item_id": Uuid::now_v7(), "qty": "5"}]
        }))
        .unwrap();
        assert_eq!(req.issue_type, IssueType::Sale);
        assert_eq!(req.lines[0].lot_id, None);
        assert!(
            serde_json::from_value::<CreateStockIssueRequest>(
                json!({"issue_type": "SALE", "status": "POSTED"})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<UpdateStockIssueRequest>(json!({"issue_type": "SCRAP"}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<UpdateIssueLineRequest>(json!({"lot_id": Uuid::now_v7()}))
                .is_err()
        );
        let r: UpdateStockIssueRequest = serde_json::from_value(json!({})).unwrap();
        assert_eq!(r.vendor_id, None);
        let r: UpdateStockIssueRequest =
            serde_json::from_value(json!({"vendor_id": null})).unwrap();
        assert_eq!(r.vendor_id, Some(None));
        let id = Uuid::now_v7();
        let r: UpdateStockIssueRequest = serde_json::from_value(json!({"vendor_id": id})).unwrap();
        assert_eq!(r.vendor_id, Some(Some(id)));
    }
}
