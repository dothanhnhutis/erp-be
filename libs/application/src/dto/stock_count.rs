//! Phiếu kiểm kê (`/stock-counts`): nháp → `start` (khoá vị trí, chụp tồn sổ thành dòng) →
//! nhập số đếm (`PATCH /lines/{line_id}`, `POST /lines` cho lô tìm thấy ngoài danh sách) →
//! `post` / `cancel`.
//!
//! - Phạm vi: `location_id` (+ `zone_id`) (+ `storage_bin_id`); vị trí đòi khu vực.
//! - Số lượng theo đơn vị chính.
//! - Đếm mù: người không có `STOCK_COUNT_POST` nhận `system_qty_base` / `diff_qty_base` = `null`.

use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::stock_count::{
        CountStatus, StockCountDetail, StockCountLineRecord, StockCountRecord,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::stock_count::{StockCountFilter, StockCountSort},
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
    warehouse::ParentResponse,
};

/// `GET /stock-counts?page=&page_size=&q=&status=&location_id=&zone_id=&date_from=&date_to=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct StockCountListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong số phiếu, ghi chú.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<CountStatus>,
    pub location_id: Option<Uuid>,
    pub zone_id: Option<Uuid>,
    /// `YYYY-MM-DD` (ngày bắt đầu đếm; chưa đếm thì ngày tạo — giờ Việt Nam), cả 2 đầu.
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    /// Cột: `status` (mặc định asc), `count_number` | `started_at` | `created_at` | `updated_at`
    /// (mặc định desc). Vắng mặt → `created_at:desc,count_number:desc`.
    pub sort: Option<SortParam<StockCountSort>>,
}

impl StockCountListQuery {
    pub fn into_filter(self) -> (StockCountFilter, PageRequest) {
        let newest = SortKey::new(StockCountSort::CreatedAt, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(StockCountSort::CountNumber, SortOrder::Desc));
        }
        (
            StockCountFilter {
                q: normalize_search(self.q),
                status: self.status,
                location_id: self.location_id,
                zone_id: self.zone_id,
                date_from: self.date_from,
                date_to: self.date_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

// ---------------------------------------------------------------- request

/// `POST /stock-counts`.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateStockCountRequest {
    pub location_id: Uuid,
    pub zone_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `PATCH /stock-counts/{id}` (chỉ phiếu nháp). Đổi phạm vi = gửi lại đủ `location_id` (+
/// `zone_id`, `storage_bin_id`; vắng = cả kho / cả khu vực).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateStockCountRequest {
    pub location_id: Option<Uuid>,
    pub zone_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `PATCH /stock-counts/{id}/lines/{line_id}`: nhập / sửa số đếm (đơn vị chính, ≥ 0).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateCountLineRequest {
    pub counted_qty_base: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /stock-counts/{id}/lines`: lô tìm thấy ngoài danh sách (vị trí trong phạm vi).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AddCountLineRequest {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub counted_qty_base: Decimal,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

// ---------------------------------------------------------------- response

#[derive(Debug, Serialize)]
pub struct StockCountResponse {
    pub id: Uuid,
    pub count_number: String,
    pub location: ParentResponse,
    pub zone: Option<ParentResponse>,
    pub bin: Option<ParentResponse>,
    pub status: CountStatus,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub started_at: Option<DateTime<Utc>>,
    pub started_by: Option<UserRefResponse>,
    pub notes: Option<String>,
    pub line_count: u64,
    pub counted_line_count: u64,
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

impl From<StockCountRecord> for StockCountResponse {
    fn from(r: StockCountRecord) -> Self {
        Self {
            id: r.id,
            count_number: r.count_number,
            location: r.location.into(),
            zone: r.zone.map(Into::into),
            bin: r.bin.map(Into::into),
            status: r.status,
            started_at: r.started_at,
            started_by: r.started_by.map(Into::into),
            notes: r.notes,
            line_count: r.line_count,
            counted_line_count: r.counted_line_count,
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
pub struct StockCountLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    /// `null` khi người xem không có quyền ghi sổ kiểm kê (đếm mù).
    pub system_qty_base: Option<Decimal>,
    pub counted_qty_base: Option<Decimal>,
    /// Đếm − sổ; `null` khi chưa đếm hoặc đếm mù.
    pub diff_qty_base: Option<Decimal>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub counted_at: Option<DateTime<Utc>>,
    pub counted_by: Option<UserRefResponse>,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl StockCountLineResponse {
    fn new(r: StockCountLineRecord, show_book: bool) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            item: r.item.into(),
            lot: r.lot.into(),
            bin: r.bin.into(),
            system_qty_base: show_book.then(|| r.system_qty_base.normalize()),
            counted_qty_base: r.counted_qty_base.map(|q| q.normalize()),
            diff_qty_base: r.diff_qty_base.filter(|_| show_book).map(|q| q.normalize()),
            counted_at: r.counted_at,
            counted_by: r.counted_by.map(Into::into),
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockCountDetailResponse {
    #[serde(flatten)]
    pub count: StockCountResponse,
    pub lines: Vec<StockCountLineResponse>,
}

impl StockCountDetailResponse {
    /// `show_book = false` → ẩn tồn sổ và chênh lệch (đếm mù).
    pub fn new(d: StockCountDetail, show_book: bool) -> Self {
        Self {
            count: d.count.into(),
            lines: d
                .lines
                .into_iter()
                .map(|l| StockCountLineResponse::new(l, show_book))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn requests_parse_and_reject_unknown_fields() {
        let req: CreateStockCountRequest =
            serde_json::from_value(json!({"location_id": Uuid::now_v7()})).unwrap();
        assert_eq!(req.zone_id, None);
        assert!(
            serde_json::from_value::<UpdateCountLineRequest>(json!({"system_qty_base": "1"}))
                .is_err()
        );
        let q: StockCountListQuery = serde_json::from_value(json!({"status": "COUNTING"})).unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(filter.status, Some(CountStatus::Counting));
    }
}
