//! Sản xuất: công thức (`/boms`) và lệnh sản xuất (`/production-orders`).
//!
//! - Số lượng `*_qty_base` theo đơn vị chính của hàng; số lượng trên chứng từ (`*_qty`) theo
//!   đơn vị đã chọn (`uom_id`, vắng → đơn vị chính).
//! - BOM: nội dung (pha + dòng) gửi cả khối khi tạo và khi thay (`PUT /boms/{id}/content`).
//!   Pha chế: mỗi dòng gắn `phase_code` của một pha; chiết rót: không có pha.
//! - PATCH: trường vắng mặt = giữ nguyên; `notes: ""` / `effective_to: null` = xoá.

use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        production::{
            BomDetail, BomLineRecord, BomPhaseRecord, BomRecord, BomStatus, MaterialShortage,
            OrderIssueRef, OrderMaterialRecord, OrderPhaseRecord, ProductionOrderDetail,
            ProductionOrderRecord, ProductionOrderRef, ProductionOrderStatus,
            ProductionReceiptRecord, ProductionReturnLineRecord, ProductionReturnRecord,
            ProductionType, ReservationRecord, ReservationStatus,
        },
        stock::StockDocStatus,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{
        bom::{BomFilter, BomSort},
        production::{ProductionOrderFilter, ProductionOrderSort, ReserveOutcome},
    },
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
    stock::{LotSummaryResponse, StockBinResponse},
};

// ================================================================ dùng chung

#[derive(Debug, Serialize)]
pub struct ProductionOrderRefResponse {
    pub id: Uuid,
    pub order_number: String,
    pub batch_no: String,
}

impl From<ProductionOrderRef> for ProductionOrderRefResponse {
    fn from(r: ProductionOrderRef) -> Self {
        Self {
            id: r.id,
            order_number: r.order_number,
            batch_no: r.batch_no,
        }
    }
}

/// Body chỉ có lý do (trả lại công thức, huỷ lệnh, huỷ phiếu trả).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReasonRequest {
    #[validate(length(max = 1000, message = "Lý do tối đa 1000 ký tự"))]
    pub reason: String,
}

// ================================================================ BOM

/// `GET /boms?page=&page_size=&q=&item_id=&component_item_id=&production_type=&status=&submitted=&effective_on=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct BomListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong mã / tên hàng ra, ghi chú.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    /// Công thức có dùng hàng này làm thành phần.
    pub component_item_id: Option<Uuid>,
    pub production_type: Option<ProductionType>,
    pub status: Option<BomStatus>,
    /// `true` = nháp đã gửi duyệt (chờ duyệt), `false` = nháp chưa gửi.
    pub submitted: Option<bool>,
    /// Công thức đang dùng (ACTIVE) có hiệu lực tại ngày này.
    pub effective_on: Option<NaiveDate>,
    /// Cột: `item_code` | `status` (mặc định asc), `version` | `effective_from` | `created_at` |
    /// `updated_at` (mặc định desc). Vắng mặt → `item_code:asc,version:desc`.
    pub sort: Option<SortParam<BomSort>>,
}

impl BomListQuery {
    pub fn into_filter(self) -> (BomFilter, PageRequest) {
        let by_item = SortKey::new(BomSort::ItemCode, SortOrder::Asc);
        let mut sort = sort_keys(self.sort, by_item);
        if sort == [by_item] {
            sort.push(SortKey::new(BomSort::Version, SortOrder::Desc));
        }
        (
            BomFilter {
                q: normalize_search(self.q),
                item_id: self.item_id,
                component_item_id: self.component_item_id,
                production_type: self.production_type,
                status: self.status,
                submitted: self.submitted,
                effective_on: self.effective_on,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

/// Pha (pha chế): mã A, B, C… (chữ hoa, số, `.`, `_`, `-`; tối đa 10 ký tự), duy nhất trong công
/// thức; thứ tự thực hiện = thứ tự trong danh sách.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct BomPhaseRequest {
    pub code: String,
    pub name: String,
    /// Nhiệt độ, tốc độ khuấy, thời gian…
    #[validate(length(max = 5000, message = "Hướng dẫn của pha tối đa 5000 ký tự"))]
    pub instructions: Option<String>,
}

/// Một thành phần. `qty` theo `uom_id` (vắng → đơn vị chính), cho lượng quy chiếu của công thức.
/// `scrap_rate` = hao hụt [0, 1), vd `0.02` = 2 %.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct BomLineRequest {
    pub phase_code: Option<String>,
    pub component_item_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    #[serde(default)]
    pub scrap_rate: Decimal,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `PUT /boms/{id}/content` (chỉ nháp): thay toàn bộ pha + dòng. Tối đa 50 pha, 500 dòng.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct BomContentRequest {
    #[serde(default)]
    #[validate(nested)]
    pub phases: Vec<BomPhaseRequest>,
    #[validate(nested)]
    pub lines: Vec<BomLineRequest>,
}

/// `POST /boms`: version tự cấp (lớn nhất của hàng + 1). `yield_rate` (0, 1], mặc định 1.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateBomRequest {
    pub item_id: Uuid,
    pub production_type: ProductionType,
    /// Lượng quy chiếu (vd công thức cho 100 kg / cho 24 hộp).
    pub output_qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub yield_rate: Option<Decimal>,
    pub effective_from: NaiveDate,
    /// Hiệu lực tới trước ngày này; vắng = không hạn.
    pub effective_to: Option<NaiveDate>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default)]
    #[validate(nested)]
    pub phases: Vec<BomPhaseRequest>,
    #[validate(nested)]
    pub lines: Vec<BomLineRequest>,
}

/// `PATCH /boms/{id}` (chỉ nháp). Không đổi hàng ra / loại sản xuất.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateBomRequest {
    pub output_qty: Option<Decimal>,
    pub uom_id: Option<Uuid>,
    pub yield_rate: Option<Decimal>,
    pub effective_from: Option<NaiveDate>,
    /// `null` = không hạn.
    #[serde(default, deserialize_with = "nullable")]
    pub effective_to: Option<Option<NaiveDate>>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /boms/{id}/copy`: chép sang version mới (nháp) hiệu lực từ ngày này.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CopyBomRequest {
    pub effective_from: NaiveDate,
}

#[derive(Debug, Serialize)]
pub struct BomResponse {
    pub id: Uuid,
    pub item: ItemRefResponse,
    pub production_type: ProductionType,
    pub version: i32,
    pub output_qty: Decimal,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub output_qty_base: Decimal,
    pub yield_rate: Decimal,
    pub status: BomStatus,
    /// Nháp đã gửi duyệt.
    pub submitted: bool,
    pub effective_from: NaiveDate,
    pub effective_to: Option<NaiveDate>,
    pub notes: Option<String>,
    pub line_count: u64,
    pub created_by: UserRefResponse,
    pub submitted_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub submitted_at: Option<DateTime<Utc>>,
    pub approved_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub approved_at: Option<DateTime<Utc>>,
    /// Lý do trả lại gần nhất.
    pub review_notes: Option<String>,
    pub obsoleted_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub obsoleted_at: Option<DateTime<Utc>>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<BomRecord> for BomResponse {
    fn from(r: BomRecord) -> Self {
        Self {
            id: r.id,
            item: r.item.into(),
            production_type: r.production_type,
            version: r.version,
            output_qty: r.output_qty.normalize(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            output_qty_base: r.output_qty_base.normalize(),
            yield_rate: r.yield_rate.normalize(),
            status: r.status,
            submitted: r.submitted_at.is_some() && r.status == BomStatus::Draft,
            effective_from: r.effective_from,
            effective_to: r.effective_to,
            notes: r.notes,
            line_count: r.line_count,
            created_by: r.created_by.into(),
            submitted_by: r.submitted_by.map(Into::into),
            submitted_at: r.submitted_at,
            approved_by: r.approved_by.map(Into::into),
            approved_at: r.approved_at,
            review_notes: r.review_notes,
            obsoleted_by: r.obsoleted_by.map(Into::into),
            obsoleted_at: r.obsoleted_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BomPhaseResponse {
    pub id: Uuid,
    pub seq: i32,
    pub code: String,
    pub name: String,
    pub instructions: Option<String>,
}

impl From<BomPhaseRecord> for BomPhaseResponse {
    fn from(p: BomPhaseRecord) -> Self {
        Self {
            id: p.id,
            seq: p.seq,
            code: p.code,
            name: p.name,
            instructions: p.instructions,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BomLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub phase_code: Option<String>,
    pub component: ItemRefResponse,
    /// `false` = hàng không quản lý tồn (nước RO): không giữ / xuất kho.
    pub is_stock_tracked: bool,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub scrap_rate: Decimal,
    pub notes: Option<String>,
}

impl From<BomLineRecord> for BomLineResponse {
    fn from(l: BomLineRecord) -> Self {
        Self {
            id: l.id,
            line_no: l.line_no,
            phase_code: l.phase_code,
            component: l.component.into(),
            is_stock_tracked: l.is_stock_tracked,
            uom_id: l.uom_id,
            uom_code: l.uom_code,
            uom_name: l.uom_name,
            conversion_factor: l.conversion_factor.normalize(),
            qty: l.qty.normalize(),
            qty_base: l.qty_base.normalize(),
            scrap_rate: l.scrap_rate.normalize(),
            notes: l.notes,
        }
    }
}

/// `GET /boms/{id}`: đầu công thức + pha (theo thứ tự) + dòng (theo pha rồi số dòng).
#[derive(Debug, Serialize)]
pub struct BomDetailResponse {
    #[serde(flatten)]
    pub bom: BomResponse,
    pub phases: Vec<BomPhaseResponse>,
    pub lines: Vec<BomLineResponse>,
}

impl From<BomDetail> for BomDetailResponse {
    fn from(d: BomDetail) -> Self {
        Self {
            bom: d.bom.into(),
            phases: d.phases.into_iter().map(Into::into).collect(),
            lines: d.lines.into_iter().map(Into::into).collect(),
        }
    }
}

// ================================================================ lệnh sản xuất

/// `GET /production-orders?page=&page_size=&q=&status=&production_type=&item_id=&bom_id=&material_item_id=&planned_from=&planned_to=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct ProductionOrderListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong số lệnh, số lô ra, mã / tên hàng, ghi chú.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<ProductionOrderStatus>,
    pub production_type: Option<ProductionType>,
    pub item_id: Option<Uuid>,
    pub bom_id: Option<Uuid>,
    /// Lệnh có dòng định mức dùng hàng này.
    pub material_item_id: Option<Uuid>,
    /// Ngày bắt đầu kế hoạch, cả 2 đầu.
    pub planned_from: Option<NaiveDate>,
    pub planned_to: Option<NaiveDate>,
    /// Cột: `status` (mặc định asc), `order_number` | `planned_start` | `created_at` |
    /// `updated_at` (mặc định desc). Vắng mặt → `planned_start:desc,order_number:desc`.
    pub sort: Option<SortParam<ProductionOrderSort>>,
}

impl ProductionOrderListQuery {
    pub fn into_filter(self) -> (ProductionOrderFilter, PageRequest) {
        let newest = SortKey::new(ProductionOrderSort::PlannedStart, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        if sort == [newest] {
            sort.push(SortKey::new(
                ProductionOrderSort::OrderNumber,
                SortOrder::Desc,
            ));
        }
        (
            ProductionOrderFilter {
                q: normalize_search(self.q),
                status: self.status,
                production_type: self.production_type,
                item_id: self.item_id,
                bom_id: self.bom_id,
                material_item_id: self.material_item_id,
                planned_from: self.planned_from,
                planned_to: self.planned_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

/// `POST /production-orders`: gửi đúng một trong `bom_id` / `item_id` (theo hàng → công thức
/// đang dùng có hiệu lực tại `planned_start`). `batch_no` vắng → hệ thống cấp `LOTyymm-nnnn`.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateProductionOrderRequest {
    pub bom_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub batch_no: Option<String>,
    /// Số lô thị trường (nhiều mẻ dùng chung); trống → chưa đặt.
    pub market_lot_code: Option<String>,
    pub planned_qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub planned_start: NaiveDate,
    pub planned_end: NaiveDate,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `PATCH /production-orders/{id}`: lệnh nháp sửa mọi trường; lệnh đã phát / đang sản xuất chỉ
/// sửa `market_lot_code` (chuỗi rỗng = xoá).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateProductionOrderRequest {
    pub bom_id: Option<Uuid>,
    pub batch_no: Option<String>,
    pub market_lot_code: Option<String>,
    pub planned_qty: Option<Decimal>,
    pub uom_id: Option<Uuid>,
    pub planned_start: Option<NaiveDate>,
    pub planned_end: Option<NaiveDate>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// Giữ đúng (lô, vị trí) này, theo đơn vị chính.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReservationItemRequest {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub qty_base: Decimal,
}

/// `POST /production-orders/{id}/release` và `/reservations`: các dòng giữ chỉ định (hàng theo
/// lô); hàng không theo lô server tự giữ theo FEFO. Tối đa 500 dòng.
#[derive(Debug, Default, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReserveRequest {
    #[serde(default)]
    #[validate(nested)]
    pub reservations: Vec<ReservationItemRequest>,
}

/// Một dòng trả: lô đã xuất cho lệnh về vị trí `storage_bin_id` (đúng trạng thái QC của lô).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReturnLineRequest {
    pub material_id: Option<Uuid>,
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /production-orders/{id}/returns`: lập + ghi sổ phiếu trả ngay. `returned_at` vắng →
/// hiện tại; không được sau hiện tại.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ProductionReturnRequest {
    pub returned_at: Option<DateTime<Utc>>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[validate(nested)]
    pub lines: Vec<ReturnLineRequest>,
}

/// Lượng dùng / hỏng (đơn vị chính) của một dòng định mức; lệch phải ghi chú.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct MaterialUsageRequest {
    pub material_id: Uuid,
    pub used_qty_base: Option<Decimal>,
    pub damaged_qty_base: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /production-orders/{id}/complete`: nhập lô ra (mã = số lô ra của lệnh) vào
/// `storage_bin_id`. Chiết rót: mọi dòng bao bì phải khai `used_qty_base` + `damaged_qty_base`.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CompleteProductionOrderRequest {
    pub produced_qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub storage_bin_id: Uuid,
    /// Thời điểm nhập kho; vắng → hiện tại.
    pub completed_at: Option<DateTime<Utc>>,
    /// NSX; vắng → ngày nhập kho.
    pub mfg_date: Option<NaiveDate>,
    /// HSD; vắng → tính theo hạn dùng của hàng (chiết rót: không quá HSD bán thành phẩm).
    pub expiry_date: Option<NaiveDate>,
    /// Số lô thị trường; vắng → lấy của lệnh.
    pub market_lot_code: Option<String>,
    pub package_count: Option<i32>,
    #[serde(default)]
    #[validate(nested)]
    pub materials: Vec<MaterialUsageRequest>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `GET /production-orders/{id}/completion-defaults?mfg_date=`
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CompletionDefaultsQuery {
    pub mfg_date: Option<NaiveDate>,
}

#[derive(Debug, Serialize)]
pub struct CompletionDefaultsResponse {
    pub production_type: ProductionType,
    /// Hạn dùng (tháng) của hàng; vắng → hàng chưa khai.
    pub shelf_life_months: Option<i32>,
    /// HSD sớm nhất của các lô bán thành phẩm đã xuất cho lệnh (chiết rót không được vượt).
    pub bulk_expiry_min: Option<NaiveDate>,
    pub mfg_date: NaiveDate,
    /// HSD tính sẵn theo `mfg_date`.
    pub expiry_date: Option<NaiveDate>,
    pub market_lot_code: Option<String>,
}

impl From<domain::repositories::production::CompletionDefaults> for CompletionDefaultsResponse {
    fn from(d: domain::repositories::production::CompletionDefaults) -> Self {
        Self {
            production_type: d.production_type,
            shelf_life_months: d.shelf_life_months,
            bulk_expiry_min: d.bulk_expiry_min,
            mfg_date: d.mfg_date,
            expiry_date: d.expiry_date,
            market_lot_code: d.market_lot_code,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ProductionOrderResponse {
    pub id: Uuid,
    pub order_number: String,
    pub production_type: ProductionType,
    pub item: ItemRefResponse,
    pub bom_id: Uuid,
    pub bom_version: i32,
    pub bom_status: BomStatus,
    pub batch_no: String,
    pub market_lot_code: Option<String>,
    pub planned_qty: Decimal,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub planned_qty_base: Decimal,
    pub planned_start: NaiveDate,
    pub planned_end: NaiveDate,
    pub status: ProductionOrderStatus,
    pub notes: Option<String>,
    pub produced_qty_base: Option<Decimal>,
    pub created_by: UserRefResponse,
    pub released_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub released_at: Option<DateTime<Utc>>,
    pub completed_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub completed_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<ProductionOrderRecord> for ProductionOrderResponse {
    fn from(r: ProductionOrderRecord) -> Self {
        Self {
            id: r.id,
            order_number: r.order_number,
            production_type: r.production_type,
            item: r.item.into(),
            bom_id: r.bom.id,
            bom_version: r.bom.version,
            bom_status: r.bom.status,
            batch_no: r.batch_no,
            market_lot_code: r.market_lot_code,
            planned_qty: r.planned_qty.normalize(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            planned_qty_base: r.planned_qty_base.normalize(),
            planned_start: r.planned_start,
            planned_end: r.planned_end,
            status: r.status,
            notes: r.notes,
            produced_qty_base: r.produced_qty_base.map(|d| d.normalize()),
            created_by: r.created_by.into(),
            released_by: r.released_by.map(Into::into),
            released_at: r.released_at,
            completed_by: r.completed_by.map(Into::into),
            completed_at: r.completed_at,
            cancelled_by: r.cancelled_by.map(Into::into),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct OrderPhaseResponse {
    pub id: Uuid,
    pub seq: i32,
    pub code: String,
    pub name: String,
    pub instructions: Option<String>,
}

impl From<OrderPhaseRecord> for OrderPhaseResponse {
    fn from(p: OrderPhaseRecord) -> Self {
        Self {
            id: p.id,
            seq: p.seq,
            code: p.code,
            name: p.name,
            instructions: p.instructions,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct OrderMaterialResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub phase_code: Option<String>,
    pub item: ItemRefResponse,
    pub is_stock_tracked: bool,
    pub is_lot_managed: bool,
    /// Định mức cho lượng lệnh, chưa tính hao hụt.
    pub standard_qty_base: Decimal,
    pub scrap_rate: Decimal,
    /// Lượng cần xuất (đã tính hiệu suất + hao hụt, làm tròn lên).
    pub required_qty_base: Decimal,
    pub issued_qty_base: Decimal,
    pub returned_qty_base: Decimal,
    /// Đã xuất − đã trả.
    pub net_issued_qty_base: Decimal,
    /// Còn phải xuất.
    pub remaining_qty_base: Decimal,
    pub used_qty_base: Option<Decimal>,
    pub damaged_qty_base: Option<Decimal>,
    pub variance_notes: Option<String>,
}

impl From<OrderMaterialRecord> for OrderMaterialResponse {
    fn from(m: OrderMaterialRecord) -> Self {
        Self {
            net_issued_qty_base: m.net_issued_qty_base(),
            remaining_qty_base: m.remaining_qty_base(),
            id: m.id,
            line_no: m.line_no,
            phase_code: m.phase_code,
            item: m.item.into(),
            is_stock_tracked: m.is_stock_tracked,
            is_lot_managed: m.is_lot_managed,
            standard_qty_base: m.standard_qty_base.normalize(),
            scrap_rate: m.scrap_rate.normalize(),
            required_qty_base: m.required_qty_base.normalize(),
            issued_qty_base: m.issued_qty_base.normalize(),
            returned_qty_base: m.returned_qty_base.normalize(),
            used_qty_base: m.used_qty_base.map(|d| d.normalize()),
            damaged_qty_base: m.damaged_qty_base.map(|d| d.normalize()),
            variance_notes: m.variance_notes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ReservationResponse {
    pub id: Uuid,
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    pub qty_base: Decimal,
    pub status: ReservationStatus,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<ReservationRecord> for ReservationResponse {
    fn from(r: ReservationRecord) -> Self {
        Self {
            id: r.id,
            item: r.item.into(),
            lot: r.lot.into(),
            bin: r.bin.into(),
            qty_base: r.qty_base.normalize(),
            status: r.status,
            created_by: r.created_by.into(),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct OrderIssueResponse {
    pub id: Uuid,
    pub issue_number: String,
    pub status: StockDocStatus,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub issued_at: DateTime<Utc>,
    pub line_count: u64,
}

impl From<OrderIssueRef> for OrderIssueResponse {
    fn from(r: OrderIssueRef) -> Self {
        Self {
            id: r.id,
            issue_number: r.issue_number,
            status: r.status,
            issued_at: r.issued_at,
            line_count: r.line_count,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ProductionReturnLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub material_id: Uuid,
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
}

impl From<ProductionReturnLineRecord> for ProductionReturnLineResponse {
    fn from(l: ProductionReturnLineRecord) -> Self {
        Self {
            id: l.id,
            line_no: l.line_no,
            material_id: l.material_id,
            item: l.item.into(),
            lot: l.lot.into(),
            bin: l.bin.into(),
            uom_id: l.uom_id,
            uom_code: l.uom_code,
            uom_name: l.uom_name,
            conversion_factor: l.conversion_factor.normalize(),
            qty: l.qty.normalize(),
            qty_base: l.qty_base.normalize(),
            notes: l.notes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ProductionReturnResponse {
    pub id: Uuid,
    pub return_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub returned_at: DateTime<Utc>,
    pub status: StockDocStatus,
    pub notes: Option<String>,
    pub created_by: UserRefResponse,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    pub lines: Vec<ProductionReturnLineResponse>,
}

impl From<ProductionReturnRecord> for ProductionReturnResponse {
    fn from(r: ProductionReturnRecord) -> Self {
        Self {
            id: r.id,
            return_number: r.return_number,
            returned_at: r.returned_at,
            status: r.status,
            notes: r.notes,
            created_by: r.created_by.into(),
            cancelled_by: r.cancelled_by.map(Into::into),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            lines: r.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ProductionReceiptResponse {
    pub id: Uuid,
    pub receipt_number: String,
    pub lot: LotSummaryResponse,
    pub mfg_date: Option<NaiveDate>,
    pub bin: StockBinResponse,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub unit_cost_vnd: Decimal,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
    pub notes: Option<String>,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<ProductionReceiptRecord> for ProductionReceiptResponse {
    fn from(r: ProductionReceiptRecord) -> Self {
        Self {
            id: r.id,
            receipt_number: r.receipt_number,
            lot: r.lot.into(),
            mfg_date: r.mfg_date,
            bin: r.bin.into(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            qty: r.qty.normalize(),
            qty_base: r.qty_base.normalize(),
            unit_cost_vnd: r.unit_cost_vnd.normalize(),
            received_at: r.received_at,
            notes: r.notes,
            created_by: r.created_by.into(),
            created_at: r.created_at,
        }
    }
}

/// `GET /production-orders/{id}`: đầu lệnh + pha + định mức (đã xuất / trả) + phần đang giữ +
/// phiếu xuất / trả + phiếu nhập thành phẩm.
#[derive(Debug, Serialize)]
pub struct ProductionOrderDetailResponse {
    #[serde(flatten)]
    pub order: ProductionOrderResponse,
    pub phases: Vec<OrderPhaseResponse>,
    pub materials: Vec<OrderMaterialResponse>,
    pub reservations: Vec<ReservationResponse>,
    pub issues: Vec<OrderIssueResponse>,
    pub returns: Vec<ProductionReturnResponse>,
    pub receipt: Option<ProductionReceiptResponse>,
}

impl From<ProductionOrderDetail> for ProductionOrderDetailResponse {
    fn from(d: ProductionOrderDetail) -> Self {
        Self {
            order: d.order.into(),
            phases: d.phases.into_iter().map(Into::into).collect(),
            materials: d.materials.into_iter().map(Into::into).collect(),
            reservations: d.reservations.into_iter().map(Into::into).collect(),
            issues: d.issues.into_iter().map(Into::into).collect(),
            returns: d.returns.into_iter().map(Into::into).collect(),
            receipt: d.receipt.map(Into::into),
        }
    }
}

/// Tình hình nguyên vật liệu theo hàng.
#[derive(Debug, Serialize)]
pub struct MaterialShortageResponse {
    pub item: ItemRefResponse,
    pub is_lot_managed: bool,
    pub required_qty_base: Decimal,
    pub issued_qty_base: Decimal,
    pub reserved_qty_base: Decimal,
    /// Tồn còn dùng được chưa ai giữ (lô đã duyệt, còn hạn tới hết kế hoạch, vị trí bảo quản).
    pub available_qty_base: Decimal,
    /// Thiếu thật (hàng theo lô: đã trừ tồn còn dùng được — chỉ cần chọn lô để giữ).
    pub short_qty_base: Decimal,
}

impl From<MaterialShortage> for MaterialShortageResponse {
    fn from(s: MaterialShortage) -> Self {
        Self {
            item: s.item.into(),
            is_lot_managed: s.is_lot_managed,
            required_qty_base: s.required_qty_base,
            issued_qty_base: s.issued_qty_base,
            reserved_qty_base: s.reserved_qty_base,
            available_qty_base: s.available_qty_base,
            short_qty_base: s.short_qty_base,
        }
    }
}

/// Kết quả phát lệnh / giữ thêm: chi tiết lệnh + các hàng còn thiếu.
#[derive(Debug, Serialize)]
pub struct ReserveResponse {
    #[serde(flatten)]
    pub order: ProductionOrderDetailResponse,
    pub shortages: Vec<MaterialShortageResponse>,
}

impl From<ReserveOutcome> for ReserveResponse {
    fn from(o: ReserveOutcome) -> Self {
        Self {
            order: o.detail.into(),
            shortages: o.shortages.into_iter().map(Into::into).collect(),
        }
    }
}
