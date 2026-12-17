use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        customer_return::{
            CustomerReturnDetail, CustomerReturnLineRecord, CustomerReturnRecord, IssueRef,
            ReturnDecision, ReturnableLine,
        },
        stock::StockDocStatus,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::customer_return::{CustomerReturnFilter, CustomerReturnSort},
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
    sales::{CustomerRefResponse, SalesOrderRefResponse},
    stock::{LotSummaryResponse, StockBinResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct CustomerReturnListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub customer_id: Option<Uuid>,
    pub sales_order_id: Option<Uuid>,
    pub issue_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub qc_pending: Option<bool>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Option<SortParam<CustomerReturnSort>>,
}

impl CustomerReturnListQuery {
    pub fn into_filter(self) -> (CustomerReturnFilter, PageRequest) {
        let newest = SortKey::new(CustomerReturnSort::ReturnedAt, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                CustomerReturnSort::ReturnNumber,
                SortOrder::Desc,
            ));
        }
        (
            CustomerReturnFilter {
                q: normalize_search(self.q),
                status: self.status,
                customer_id: self.customer_id,
                sales_order_id: self.sales_order_id,
                issue_id: self.issue_id,
                lot_id: self.lot_id,
                qc_pending: self.qc_pending,
                date_from: self.date_from,
                date_to: self.date_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct ReturnableQuery {
    pub issue_id: Uuid,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CustomerReturnLineRequest {
    pub issue_line_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateCustomerReturnRequest {
    pub issue_id: Uuid,
    pub returned_at: Option<DateTime<Utc>>,
    #[validate(length(max = 500, message = "Lý do trả tối đa 500 ký tự"))]
    pub reason: String,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<CustomerReturnLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateCustomerReturnRequest {
    pub revision: i32,
    pub returned_at: Option<DateTime<Utc>>,
    #[validate(length(max = 500, message = "Lý do trả tối đa 500 ký tự"))]
    pub reason: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<Option<String>>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateCustomerReturnLineRequest {
    pub storage_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    #[serde(default, deserialize_with = "nullable")]
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<Option<String>>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReturnDecisionRequest {
    pub decision: ReturnDecision,
    #[validate(length(max = 500, message = "Ghi chú kết luận tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct IssueRefResponse {
    pub id: Uuid,
    pub issue_number: String,
}

impl From<IssueRef> for IssueRefResponse {
    fn from(i: IssueRef) -> Self {
        Self {
            id: i.id,
            issue_number: i.issue_number,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CustomerReturnResponse {
    pub id: Uuid,
    pub return_number: String,
    pub customer: CustomerRefResponse,
    pub issue: IssueRefResponse,
    pub sales_order: Option<SalesOrderRefResponse>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub returned_at: DateTime<Utc>,
    pub reason: String,
    pub notes: Option<String>,
    pub status: StockDocStatus,
    pub revision: i32,
    pub qc_pending_count: u64,
    pub line_count: u64,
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

impl From<CustomerReturnRecord> for CustomerReturnResponse {
    fn from(r: CustomerReturnRecord) -> Self {
        Self {
            id: r.id,
            return_number: r.return_number,
            customer: r.customer.into(),
            issue: r.issue.into(),
            sales_order: r.sales_order.map(Into::into),
            returned_at: r.returned_at,
            reason: r.reason,
            notes: r.notes,
            status: r.status,
            revision: r.revision,
            qc_pending_count: r.qc_pending_count,
            line_count: r.line_count,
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

#[derive(Debug, Serialize)]
pub struct CustomerReturnLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub issue_line_id: Uuid,
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub notes: Option<String>,
    pub decision: Option<ReturnDecision>,
    pub decided_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub decided_at: Option<DateTime<Utc>>,
    pub decision_notes: Option<String>,
}

impl From<CustomerReturnLineRecord> for CustomerReturnLineResponse {
    fn from(r: CustomerReturnLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            issue_line_id: r.issue_line_id,
            item: r.item.into(),
            lot: r.lot.into(),
            bin: r.bin.into(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            qty: r.qty.normalize(),
            qty_base: r.qty_base.normalize(),
            notes: r.notes,
            decision: r.decision,
            decided_by: r.decided_by.map(Into::into),
            decided_at: r.decided_at,
            decision_notes: r.decision_notes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CustomerReturnDetailResponse {
    #[serde(flatten)]
    pub header: CustomerReturnResponse,
    pub lines: Vec<CustomerReturnLineResponse>,
}

impl From<CustomerReturnDetail> for CustomerReturnDetailResponse {
    fn from(d: CustomerReturnDetail) -> Self {
        Self {
            header: d.header.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ReturnableLineResponse {
    pub issue_line_id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub returned_qty_base: Decimal,
    pub returnable_qty_base: Decimal,
}

impl From<ReturnableLine> for ReturnableLineResponse {
    fn from(l: ReturnableLine) -> Self {
        Self {
            returnable_qty_base: l.returnable_qty_base().normalize(),
            issue_line_id: l.issue_line_id,
            line_no: l.line_no,
            item: l.item.into(),
            lot: l.lot.into(),
            uom_id: l.uom_id,
            uom_code: l.uom_code,
            uom_name: l.uom_name,
            conversion_factor: l.conversion_factor.normalize(),
            qty: l.qty.normalize(),
            qty_base: l.qty_base.normalize(),
            returned_qty_base: l.returned_qty_base.normalize(),
        }
    }
}
