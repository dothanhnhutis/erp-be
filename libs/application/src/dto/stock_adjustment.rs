//! Phiếu điều chỉnh tồn (`/stock-adjustments`, `/stock-adjustments/{id}/lines/{line_id}`).
//!
//! - Lý do: `DAMAGE` / `LOSS` / `EXPIRED` (chỉ giảm), `FOUND` (chỉ tăng), `OTHER` (cả hai).
//! - Mỗi dòng: lô + vị trí + lượng chênh theo đơn vị chính (dương = tăng, âm = giảm). Hàng lấy
//!   theo lô.
//! - PATCH: trường vắng mặt = giữ nguyên; văn bản `""` = xoá.

use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        stock::StockDocStatus,
        stock_adjustment::{
            AdjustmentReason, StockAdjustmentDetail, StockAdjustmentLineRecord,
            StockAdjustmentRecord,
        },
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::stock_adjustment::{StockAdjustmentFilter, StockAdjustmentSort},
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

/// `GET /stock-adjustments?page=&page_size=&q=&status=&reason_code=&item_id=&lot_id=&location_id=&date_from=&date_to=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct StockAdjustmentListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong số phiếu, lý do, ghi chú.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub reason_code: Option<AdjustmentReason>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    /// `YYYY-MM-DD` (ngày điều chỉnh, giờ Việt Nam), tính cả 2 đầu.
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    /// Cột: `status` (mặc định asc), `adjustment_number` | `adjusted_at` | `created_at` |
    /// `updated_at` (mặc định desc). Vắng mặt → `adjusted_at:desc,adjustment_number:desc`.
    pub sort: Option<SortParam<StockAdjustmentSort>>,
}

impl StockAdjustmentListQuery {
    pub fn into_filter(self) -> (StockAdjustmentFilter, PageRequest) {
        let newest = SortKey::new(StockAdjustmentSort::AdjustedAt, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                StockAdjustmentSort::AdjustmentNumber,
                SortOrder::Desc,
            ));
        }
        (
            StockAdjustmentFilter {
                q: normalize_search(self.q),
                status: self.status,
                reason_code: self.reason_code,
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

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct AdjustmentLineRequest {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    /// Đơn vị chính; dương = tăng, âm = giảm, khác 0.
    pub qty_delta_base: Decimal,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /stock-adjustments`. `adjusted_at` vắng → lúc tạo phiếu; không được sau hiện tại.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateStockAdjustmentRequest {
    pub adjusted_at: Option<DateTime<Utc>>,
    pub reason_code: AdjustmentReason,
    #[validate(length(max = 255, message = "Lý do điều chỉnh tối đa 255 ký tự"))]
    pub reason: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<AdjustmentLineRequest>,
}

/// `PATCH /stock-adjustments/{id}` (chỉ phiếu nháp). Đổi `reason_code` → mọi dòng phải hợp
/// chiều của lý do mới.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateStockAdjustmentRequest {
    pub adjusted_at: Option<DateTime<Utc>>,
    pub reason_code: Option<AdjustmentReason>,
    #[validate(length(max = 255, message = "Lý do điều chỉnh tối đa 255 ký tự"))]
    pub reason: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `PATCH /stock-adjustments/{id}/lines/{line_id}`. Không đổi được lô / vị trí.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateAdjustmentLineRequest {
    pub qty_delta_base: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

// ---------------------------------------------------------------- response

#[derive(Debug, Serialize)]
pub struct StockAdjustmentResponse {
    pub id: Uuid,
    pub adjustment_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub adjusted_at: DateTime<Utc>,
    pub reason_code: AdjustmentReason,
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

impl From<StockAdjustmentRecord> for StockAdjustmentResponse {
    fn from(r: StockAdjustmentRecord) -> Self {
        Self {
            id: r.id,
            adjustment_number: r.adjustment_number,
            adjusted_at: r.adjusted_at,
            reason_code: r.reason_code,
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
pub struct StockAdjustmentLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    pub qty_delta_base: Decimal,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<StockAdjustmentLineRecord> for StockAdjustmentLineResponse {
    fn from(r: StockAdjustmentLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            item: r.item.into(),
            lot: r.lot.into(),
            bin: r.bin.into(),
            qty_delta_base: r.qty_delta_base.normalize(),
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockAdjustmentDetailResponse {
    #[serde(flatten)]
    pub adjustment: StockAdjustmentResponse,
    pub lines: Vec<StockAdjustmentLineResponse>,
}

impl From<StockAdjustmentDetail> for StockAdjustmentDetailResponse {
    fn from(d: StockAdjustmentDetail) -> Self {
        Self {
            adjustment: d.adjustment.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn requests_parse_and_reject_unknown_fields() {
        let req: CreateStockAdjustmentRequest = serde_json::from_value(json!({
            "reason_code": "DAMAGE",
            "lines": [{"lot_id": Uuid::now_v7(), "storage_bin_id": Uuid::now_v7(),
                       "qty_delta_base": "-2.5"}]
        }))
        .unwrap();
        assert_eq!(req.reason_code, AdjustmentReason::Damage);
        assert_eq!(req.lines[0].qty_delta_base, "-2.5".parse().unwrap());
        assert!(
            serde_json::from_value::<CreateStockAdjustmentRequest>(json!({"reason_code": "THEFT"}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<UpdateAdjustmentLineRequest>(
                json!({"lot_id": Uuid::now_v7()})
            )
            .is_err()
        );
        let q: StockAdjustmentListQuery = serde_json::from_value(json!({})).unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(filter.sort.len(), 2);
    }
}
