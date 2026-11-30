//! Phiếu chuyển kho (`/stock-transfers`, `/stock-transfers/{id}/lines/{line_id}`).
//!
//! - Mỗi dòng: lô + vị trí đi + vị trí đến + số lượng (đơn vị vắng → đơn vị chính của hàng).
//!   Hàng lấy theo lô.
//! - Vị trí đến hợp trạng thái QC của lô: chờ QC → tạm trữ; đã duyệt → bảo quản; không đạt →
//!   hàng trả về / loại bỏ. Kiểm lại lúc ghi sổ theo trạng thái lô lúc đó.
//! - PATCH: trường vắng mặt = giữ nguyên; văn bản `""` = xoá.

use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        stock::StockDocStatus,
        stock_transfer::{StockTransferDetail, StockTransferLineRecord, StockTransferRecord},
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::stock_transfer::{StockTransferFilter, StockTransferSort},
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
    purchasing::{ItemRefResponse, UserRefResponse},
    stock::{LotSummaryResponse, StockBinResponse},
};

/// `GET /stock-transfers?page=&page_size=&q=&status=&item_id=&lot_id=&location_id=&date_from=&date_to=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct StockTransferListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong số phiếu, lý do, ghi chú.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    /// Chỉ phiếu có dòng của hàng / lô này.
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    /// Chỉ phiếu có dòng đi hoặc đến kho này.
    pub location_id: Option<Uuid>,
    /// `YYYY-MM-DD` (ngày chuyển, giờ Việt Nam), tính cả 2 đầu.
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    /// Cột: `status` (mặc định asc), `transfer_number` | `transferred_at` | `created_at` |
    /// `updated_at` (mặc định desc). Vắng mặt → `transferred_at:desc,transfer_number:desc`.
    pub sort: Option<SortParam<StockTransferSort>>,
}

impl StockTransferListQuery {
    pub fn into_filter(self) -> (StockTransferFilter, PageRequest) {
        let newest = SortKey::new(StockTransferSort::TransferredAt, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                StockTransferSort::TransferNumber,
                SortOrder::Desc,
            ));
        }
        (
            StockTransferFilter {
                q: normalize_search(self.q),
                status: self.status,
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

/// Một dòng chuyển. `uom_id` vắng → đơn vị chính của hàng.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct TransferLineRequest {
    pub lot_id: Uuid,
    pub from_bin_id: Uuid,
    pub to_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /stock-transfers`. `transferred_at` vắng → lúc tạo phiếu; không được sau hiện tại.
/// `lines` có thể rỗng (thêm sau); tối đa 500 dòng mỗi lần gửi.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateStockTransferRequest {
    pub transferred_at: Option<DateTime<Utc>>,
    #[validate(length(max = 255, message = "Lý do chuyển tối đa 255 ký tự"))]
    pub reason: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<TransferLineRequest>,
}

/// `PATCH /stock-transfers/{id}` (chỉ phiếu nháp).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateStockTransferRequest {
    pub transferred_at: Option<DateTime<Utc>>,
    #[validate(length(max = 255, message = "Lý do chuyển tối đa 255 ký tự"))]
    pub reason: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `PATCH /stock-transfers/{id}/lines/{line_id}`. Không đổi được lô của dòng (xoá rồi thêm lại).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateTransferLineRequest {
    pub from_bin_id: Option<Uuid>,
    pub to_bin_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

// ---------------------------------------------------------------- response

/// Phần đầu phiếu (danh sách, và phần trên của chi tiết).
#[derive(Debug, Serialize)]
pub struct StockTransferResponse {
    pub id: Uuid,
    pub transfer_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub transferred_at: DateTime<Utc>,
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

impl From<StockTransferRecord> for StockTransferResponse {
    fn from(r: StockTransferRecord) -> Self {
        Self {
            id: r.id,
            transfer_number: r.transfer_number,
            transferred_at: r.transferred_at,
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
pub struct StockTransferLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    /// Trạng thái QC hiện tại của lô.
    pub lot: LotSummaryResponse,
    pub from_bin: StockBinResponse,
    pub to_bin: StockBinResponse,
    /// Đơn vị chuyển; mã / tên / hệ số là bản chụp lúc ghi dòng.
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<StockTransferLineRecord> for StockTransferLineResponse {
    fn from(r: StockTransferLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            item: r.item.into(),
            lot: r.lot.into(),
            from_bin: r.from_bin.into(),
            to_bin: r.to_bin.into(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            qty: r.qty.normalize(),
            qty_base: r.qty_base.normalize(),
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// `GET /stock-transfers/{id}`: phần đầu phiếu + các dòng theo `line_no`.
#[derive(Debug, Serialize)]
pub struct StockTransferDetailResponse {
    #[serde(flatten)]
    pub transfer: StockTransferResponse,
    pub lines: Vec<StockTransferLineResponse>,
}

impl From<StockTransferDetail> for StockTransferDetailResponse {
    fn from(d: StockTransferDetail) -> Self {
        Self {
            transfer: d.transfer.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_defaults_to_newest_then_number() {
        let q: StockTransferListQuery = serde_json::from_value(json!({})).unwrap();
        let (filter, page) = q.into_filter();
        assert_eq!(
            filter.sort,
            [
                SortKey::new(StockTransferSort::TransferredAt, SortOrder::Desc),
                SortKey::new(StockTransferSort::TransferNumber, SortOrder::Desc),
            ]
        );
        assert_eq!(page.page, 1);
        let q: StockTransferListQuery =
            serde_json::from_value(json!({"q": "  ", "status": "DRAFT"})).unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(filter.q, None);
        assert_eq!(filter.status, Some(StockDocStatus::Draft));
    }

    #[test]
    fn requests_reject_unknown_fields_and_lot_changes() {
        let line = json!({
            "lot_id": Uuid::now_v7(), "from_bin_id": Uuid::now_v7(),
            "to_bin_id": Uuid::now_v7(), "qty": "12.5"
        });
        let req: CreateStockTransferRequest =
            serde_json::from_value(json!({"lines": [line]})).unwrap();
        assert_eq!(req.lines[0].uom_id, None);
        assert!(
            serde_json::from_value::<CreateStockTransferRequest>(json!({"status": "POSTED"}))
                .is_err()
        );
        // Không đổi được lô / hàng của dòng.
        for field in ["lot_id", "item_id"] {
            assert!(
                serde_json::from_value::<UpdateTransferLineRequest>(
                    json!({ field: Uuid::now_v7() })
                )
                .is_err()
            );
        }
    }
}
