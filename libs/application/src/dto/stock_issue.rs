//! Phiếu xuất kho (`/stock-issues`, `/stock-issues/{id}/lines/{line_id}`) + gợi ý lô
//! (`POST /stock/pick-suggestions`).
//!
//! - Loại phiếu: `PRODUCTION` (gắn `production_order_id` — lệnh đã phát / đang sản xuất),
//!   `QC_SAMPLE`, `SALE`, `RETURN_VENDOR` (chọn NCC hoặc ghi `counterparty`), `SCRAP`. Không đổi
//!   được loại / lệnh sau khi tạo.
//! - Xuất sản xuất: mỗi dòng gắn một dòng định mức của lệnh (`material_id`, vắng thì tự gắn khi
//!   lệnh chỉ có một dòng của hàng đó); lệnh pha chế phải có người kiểm cân từng dòng
//!   (`POST /stock-issues/{id}/lines/{line_id}/verify`, khác người lập phiếu) mới ghi sổ được.
//! - Dòng gửi lên: hàng + số lượng (+ lô, vị trí, kho nếu muốn chỉ định). Server chọn lô theo
//!   FEFO và có thể tách thành nhiều dòng; hàng quản lý theo lô phải gửi `lot_id`.
//! - PATCH: trường vắng mặt = giữ nguyên; văn bản `""` / `vendor_id: null` = xoá.

use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        stock::StockDocStatus,
        stock_issue::{
            IssueType, PickedLot, StockIssueDetail, StockIssueLineRecord, StockIssueRecord,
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
    stock::{LotSummaryResponse, StockBinResponse},
};

/// `GET /stock-issues?page=&page_size=&q=&status=&issue_type=&vendor_id=&production_order_id=&item_id=&lot_id=&location_id=&date_from=&date_to=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct StockIssueListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong số phiếu, số lệnh sản xuất / số lô ra, bên nhận, lý do, ghi chú.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub issue_type: Option<IssueType>,
    pub vendor_id: Option<Uuid>,
    pub production_order_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    /// Chỉ phiếu có dòng xuất từ kho này.
    pub location_id: Option<Uuid>,
    /// `YYYY-MM-DD` (ngày xuất, giờ Việt Nam), tính cả 2 đầu.
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    /// Cột: `status` (mặc định asc), `issue_number` | `issued_at` | `created_at` | `updated_at`
    /// (mặc định desc). Vắng mặt → `issued_at:desc,issue_number:desc`.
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
                item_id: self.item_id,
                lot_id: self.lot_id,
                location_id: self.location_id,
                date_from: self.date_from,
                date_to: self.date_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

// ---------------------------------------------------------------- request

/// Một dòng xuất. `uom_id` vắng → đơn vị chính.
///
/// - Có `lot_id` + `storage_bin_id`: xuất đúng chỗ đó.
/// - Thiếu một trong hai: server chọn theo FEFO (hạn dùng sớm nhất → ngày nhận) trong các chỗ
///   khớp phần đã gửi, giới hạn trong kho `location_id` nếu có; một chỗ không đủ thì tách dòng.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct IssueLineRequest {
    pub item_id: Uuid,
    pub lot_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    /// Xuất sản xuất: dòng định mức của lệnh.
    pub material_id: Option<Uuid>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /stock-issues`. `issued_at` vắng → lúc tạo phiếu; không được sau hiện tại. `lines` có
/// thể rỗng; tối đa 500 dòng mỗi lần gửi.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateStockIssueRequest {
    pub issue_type: IssueType,
    /// Bắt buộc với `PRODUCTION`, không có với loại khác.
    pub production_order_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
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

/// `PATCH /stock-issues/{id}` (chỉ phiếu nháp). Không đổi được loại phiếu.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateStockIssueRequest {
    /// `null` = bỏ NCC.
    #[serde(default, deserialize_with = "nullable")]
    pub vendor_id: Option<Option<Uuid>>,
    #[validate(length(max = 255, message = "Bên nhận tối đa 255 ký tự"))]
    pub counterparty: Option<String>,
    pub issued_at: Option<DateTime<Utc>>,
    #[validate(length(max = 255, message = "Lý do xuất tối đa 255 ký tự"))]
    pub reason: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `PATCH /stock-issues/{id}/lines/{line_id}`. Không đổi được hàng / lô / vị trí (xoá rồi thêm).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateIssueLineRequest {
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /stock-issues/{id}/lines/bulk`: thêm nhiều dòng một lần (tối đa 200; một dòng sai →
/// không thêm dòng nào).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AddIssueLinesRequest {
    #[validate(nested)]
    pub lines: Vec<IssueLineRequest>,
}

/// `POST /stock-issues/{id}/lines/{line_id}/weigh`: số cân thực tế theo đơn vị của dòng.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct WeighIssueLineRequest {
    pub qty: Decimal,
}

/// `POST /stock/pick-suggestions`: gợi ý lô cho các dòng như lúc thêm dòng, không ghi gì.
/// `issued_at` vắng → hiện tại. Tối đa 100 dòng.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PickSuggestionRequest {
    pub issue_type: IssueType,
    /// Xuất sản xuất: tính cả phần lệnh này đang giữ, ưu tiên lô đã giữ.
    pub production_order_id: Option<Uuid>,
    pub issued_at: Option<DateTime<Utc>>,
    #[validate(nested)]
    pub lines: Vec<IssueLineRequest>,
}

// ---------------------------------------------------------------- response

#[derive(Debug, Serialize)]
pub struct StockIssueResponse {
    pub id: Uuid,
    pub issue_number: String,
    pub issue_type: IssueType,
    pub production_order: Option<ProductionOrderRefResponse>,
    pub vendor: Option<VendorRefResponse>,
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
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<StockIssueRecord> for StockIssueResponse {
    fn from(r: StockIssueRecord) -> Self {
        Self {
            id: r.id,
            issue_number: r.issue_number,
            issue_type: r.issue_type,
            production_order: r.production_order.map(Into::into),
            vendor: r.vendor.map(Into::into),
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
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockIssueLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    /// Trạng thái QC / hạn dùng hiện tại của lô.
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    /// Đơn vị xuất; mã / tên / hệ số là bản chụp lúc ghi dòng.
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    /// Số ghi sổ: SL kho lập, hoặc số cân thực tế khi đã cân.
    pub qty: Decimal,
    pub qty_base: Decimal,
    /// SL kho lập (theo công thức), cùng đơn vị với `qty`.
    pub planned_qty: Decimal,
    /// Dòng định mức của lệnh sản xuất.
    pub material_id: Option<Uuid>,
    /// Người nhập số cân thực tế.
    pub weighed_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub weighed_at: Option<DateTime<Utc>>,
    /// Người xác nhận cân (khác người cân).
    pub verified_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub verified_at: Option<DateTime<Utc>>,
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
            weighed_by: r.weighed_by.map(Into::into),
            weighed_at: r.weighed_at,
            verified_by: r.verified_by.map(Into::into),
            verified_at: r.verified_at,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// `GET /stock-issues/{id}`: phần đầu phiếu + các dòng theo `line_no`.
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
    /// Tồn hiện có tại (lô, vị trí) (đã trừ phần gợi ý cho các dòng trước trong cùng yêu cầu).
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

/// Gợi ý cho một dòng: `error` (dòng không hợp lệ) hoặc các lô + phần thiếu.
#[derive(Debug, Serialize)]
pub struct PickSuggestionResponse {
    /// Thứ tự dòng trong yêu cầu (từ 1).
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemRefResponse>,
    pub requested_qty_base: Option<Decimal>,
    pub picks: Vec<PickedLotResponse>,
    /// Phần thiếu (đơn vị chính); 0 = đủ.
    pub short_qty_base: Option<Decimal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PickSuggestionResponse {
    pub fn found(line: usize, o: PickOutcome) -> Self {
        Self {
            line,
            item: Some(o.item.into()),
            requested_qty_base: Some(o.requested_qty_base.normalize()),
            picks: o.picks.into_iter().map(Into::into).collect(),
            short_qty_base: Some(o.short_qty_base.normalize()),
            error: None,
        }
    }

    pub fn rejected(line: usize, error: String) -> Self {
        Self {
            line,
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
        // Không đổi được loại phiếu, lô, vị trí.
        assert!(
            serde_json::from_value::<UpdateStockIssueRequest>(json!({"issue_type": "SCRAP"}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<UpdateIssueLineRequest>(json!({"lot_id": Uuid::now_v7()}))
                .is_err()
        );
        // `vendor_id`: vắng / null / có giá trị.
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
