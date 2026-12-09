//! Lệnh sản xuất: nháp → phát lệnh (chụp định mức, giữ hàng) → xuất NVL (phiếu xuất PRODUCTION)
//! → trả vật tư thừa → hoàn thành (nhập lô ra) | huỷ.
//!
//! - Mọi thao tác ghi khoá đầu lệnh `FOR UPDATE` trước.
//! - Giữ hàng theo (lô, vị trí) cho từng hàng của lệnh; tổng giữ + đã xuất không vượt định mức.
//!   Hàng không theo lô: tự giữ theo FEFO (lô đã duyệt, còn hạn tới ngày kết thúc kế hoạch, vị
//!   trí bảo quản). Hàng theo lô: người dùng chọn lô.
//! - Thiếu hàng vẫn phát lệnh được: trả danh sách thiếu + thông báo mua hàng.
//! - Hoàn thành: một lần, nhập toàn bộ lô ra; nhả phần còn giữ; sau đó không xuất / trả thêm.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        production::{
            BomStatus, MaterialShortage, ProductionOrderDetail, ProductionOrderRecord,
            ProductionOrderStatus, ProductionType,
        },
        stock::{LotStatus, StockDocStatus, StockShortfall},
        warehouse::BinType,
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

/// Số lô ra trùng lệnh khác.
pub const UQ_PRODUCTION_ORDERS_BATCH_NO: &str = "uq_production_orders_batch_no";
/// Phần giữ vượt tồn (lô, vị trí): chứng từ khác vừa lấy mất / giữ trùng.
pub const CHK_STOCK_BALANCES_RESERVED: &str = "chk_stock_balances_reserved";
/// Lô có NSX / HSD riêng (tự sản xuất) không gắn lô NCC.
pub const CHK_LOTS_OWN_DATES: &str = "chk_lots_own_dates";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductionOrderSort {
    OrderNumber,
    PlannedStart,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for ProductionOrderSort {
    fn default_order(self) -> SortOrder {
        match self {
            ProductionOrderSort::Status => SortOrder::Asc,
            ProductionOrderSort::OrderNumber
            | ProductionOrderSort::PlannedStart
            | ProductionOrderSort::CreatedAt
            | ProductionOrderSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

/// `q`: số lệnh, số lô ra, mã / tên hàng, ghi chú. Ngày theo ngày bắt đầu kế hoạch, cả 2 đầu.
#[derive(Debug, Clone)]
pub struct ProductionOrderFilter {
    pub q: Option<String>,
    pub status: Option<ProductionOrderStatus>,
    pub production_type: Option<ProductionType>,
    pub item_id: Option<Uuid>,
    pub bom_id: Option<Uuid>,
    /// Có dòng định mức dùng hàng này.
    pub material_item_id: Option<Uuid>,
    pub planned_from: Option<NaiveDate>,
    pub planned_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<ProductionOrderSort>>,
}

/// Chỉ `bom_id` hoặc `item_id`: theo hàng thì lấy BOM ACTIVE có hiệu lực ngày bắt đầu.
/// `batch_no` vắng → hệ thống cấp `LOT{YYMM}-0001`. `uom_id` vắng → đơn vị chính.
#[derive(Debug, Clone)]
pub struct NewProductionOrder {
    pub bom_id: Option<Uuid>,
    pub item_id: Option<Uuid>,
    pub batch_no: Option<String>,
    pub market_lot_code: Option<String>,
    pub planned_qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub planned_start: NaiveDate,
    pub planned_end: NaiveDate,
    pub notes: Option<String>,
    pub created_by: Uuid,
}

/// `None` = giữ nguyên. Lệnh nháp: mọi trường. Lệnh đã phát / đang SX: chỉ `market_lot_code`.
#[derive(Debug, Clone, Default)]
pub struct ProductionOrderPatch {
    pub bom_id: Option<Uuid>,
    pub batch_no: Option<String>,
    /// `Some(None)` = xoá.
    pub market_lot_code: Option<Option<String>>,
    pub planned_qty: Option<Decimal>,
    pub uom_id: Option<Uuid>,
    pub planned_start: Option<NaiveDate>,
    pub planned_end: Option<NaiveDate>,
    pub notes: Option<Option<String>>,
}

impl ProductionOrderPatch {
    pub fn is_empty(&self) -> bool {
        self.market_lot_code.is_none() && self.only_market_lot_code()
    }

    /// Không đổi trường nào ngoài số lô thị trường.
    pub fn only_market_lot_code(&self) -> bool {
        self.bom_id.is_none()
            && self.batch_no.is_none()
            && self.planned_qty.is_none()
            && self.uom_id.is_none()
            && self.planned_start.is_none()
            && self.planned_end.is_none()
            && self.notes.is_none()
    }
}

/// Giữ đúng (lô, vị trí) này (theo đơn vị chính).
#[derive(Debug, Clone)]
pub struct ReservationRequest {
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub qty_base: Decimal,
}

/// Kết quả phát lệnh / giữ thêm hàng.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReserveOutcome {
    pub detail: ProductionOrderDetail,
    /// Chỉ hàng còn thiếu (`short_qty_base` > 0).
    pub shortages: Vec<MaterialShortage>,
}

/// Lượng dùng / hỏng (đơn vị chính) khai lúc hoàn thành.
#[derive(Debug, Clone)]
pub struct MaterialUsage {
    pub material_id: Uuid,
    pub used_qty_base: Option<Decimal>,
    pub damaged_qty_base: Option<Decimal>,
    pub notes: Option<String>,
}

/// Hoàn thành lệnh: nhập lô ra (mã = số lô ra của lệnh) vào `storage_bin_id`.
#[derive(Debug, Clone)]
pub struct CompletionInput {
    pub produced_qty: Decimal,
    /// Vắng → đơn vị chính.
    pub uom_id: Option<Uuid>,
    pub storage_bin_id: Uuid,
    /// Thời điểm nhập kho; vắng → lúc ghi.
    pub completed_at: Option<DateTime<Utc>>,
    /// NSX; vắng → ngày (giờ VN) của thời điểm nhập kho.
    pub mfg_date: Option<NaiveDate>,
    /// HSD tự nhập; vắng → tính theo hạn dùng của hàng (+ HSD bán thành phẩm với chiết rót).
    pub expiry_date: Option<NaiveDate>,
    /// Số lô thị trường; vắng → lấy của lệnh.
    pub market_lot_code: Option<String>,
    /// Số thùng tạo cho lô ra (chia đều, thùng cuối nhận phần lẻ).
    pub package_count: Option<i32>,
    pub materials: Vec<MaterialUsage>,
    pub notes: Option<String>,
    pub user_id: Uuid,
}

/// Một dòng trả: lô đã xuất cho lệnh về vị trí `storage_bin_id`. `material_id` vắng → tự gắn
/// khi lệnh chỉ có một dòng định mức của hàng của lô.
#[derive(Debug, Clone)]
pub struct NewReturnLine {
    pub material_id: Option<Uuid>,
    pub lot_id: Uuid,
    pub storage_bin_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewProductionReturn {
    /// Vắng → lúc ghi.
    pub returned_at: Option<DateTime<Utc>>,
    pub notes: Option<String>,
    pub lines: Vec<NewReturnLine>,
    pub user_id: Uuid,
}

/// Vì sao một dòng giữ hàng không được nhận.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReservationProblem {
    LotNotFound,
    /// Hàng của lô không có trong định mức (có quản lý tồn) của lệnh.
    NotAMaterial,
    /// Chỉ giữ lô đã duyệt.
    LotStatus(LotStatus),
    /// Lô hết hạn trước / đúng ngày kết thúc kế hoạch.
    LotExpired,
    /// Lô đã duyệt nhưng đã tới ngày kiểm lại (worker chưa kịp chuyển sang chờ kiểm nghiệm lại).
    LotRetestDue,
    BinNotFound,
    /// Chỉ giữ hàng ở vị trí bảo quản.
    BinTypeNotAllowed,
    BinCounting,
    /// Tồn chưa ai giữ tại (lô, vị trí) không đủ.
    NotEnoughStock {
        available: Decimal,
    },
    /// Vượt phần còn cần của hàng (định mức − đã xuất − đang giữ).
    ExceedsRequirement {
        remaining: Decimal,
    },
}

/// Vì sao một dòng trả không được nhận.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnLineProblem {
    /// Dòng định mức không thuộc lệnh / không khớp hàng của lô.
    MaterialNotFound,
    /// Lệnh có nhiều (hoặc không có) dòng định mức của hàng này → chỉ rõ dòng.
    MaterialRequired,
    LotNotFound,
    /// Trả quá lượng đã xuất ròng của lô cho dòng định mức (`available` theo đơn vị chính).
    ExceedsIssued {
        available: Decimal,
    },
    BinNotFound,
    BinNotUsable,
    BinCounting,
    /// Vị trí nhận phải đúng trạng thái QC của lô (đã duyệt → bảo quản…).
    BinTypeNotAllowed,
    /// Khu vực khác loại hàng.
    ZoneMismatch,
    UomNotUsable,
    FactorTooPrecise,
    /// Thời điểm trả trước lúc lô được xuất cho lệnh.
    BeforeIssued,
}

/// Vì sao thao tác trên lệnh không làm được.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderProblem {
    BomNotFound,
    /// Hàng không có BOM ACTIVE hiệu lực tại ngày bắt đầu.
    NoActiveBom,
    BomNotActive(BomStatus),
    /// Ngày bắt đầu kế hoạch nằm ngoài hiệu lực của BOM.
    BomNotEffective,
    ItemNotFound,
    /// Phải chỉ đúng một trong `bom_id` / `item_id`, và BOM phải của hàng đó.
    BomItemMismatch,
    ItemInactive,
    UomNotUsable,
    FactorTooPrecise,
    /// Số lô ra trùng lệnh khác / lô đã có.
    BatchNoTaken,
    /// `index` = thứ tự dòng giữ trong request (từ 1).
    Reservation {
        index: i32,
        problem: ReservationProblem,
    },
    /// `line` = thứ tự dòng trả trong request (từ 1).
    ReturnLine {
        line: i32,
        problem: ReturnLineProblem,
    },
    NoReturnLines,
    // ------------------------------------------------ hoàn thành
    BinNotFound,
    BinNotUsable,
    BinCounting,
    /// Vị trí nhập phải là tạm trữ (hàng cần QC) / bảo quản.
    BinTypeNotAllowed(BinType),
    ZoneMismatch,
    /// Còn phiếu xuất nháp của lệnh (số phiếu).
    DraftIssues(Vec<String>),
    /// Chưa xuất nguyên vật liệu nào (giá vốn lô ra không tính được).
    NothingIssued,
    /// Dòng khai lượng dùng không thuộc lệnh.
    MaterialNotFound(Uuid),
    /// Chiết rót: dòng bao bì phải khai lượng dùng + hỏng.
    UsageRequired {
        line_no: i32,
    },
    /// Lệch đối chiếu (xuất ròng − dùng − hỏng) khác 0 phải có ghi chú.
    VarianceNotesRequired {
        line_no: i32,
        variance: Decimal,
    },
    /// NSX sau ngày nhập kho.
    MfgDateAfterCompletion,
    /// Hạn dùng (tính ra / tự nhập) không sau NSX.
    ExpiryNotAfterMfg(NaiveDate),
    /// Chiết rót: HSD tự nhập sau HSD sớm nhất của các lô bán thành phẩm đã dùng.
    ExpiryAfterBulk(NaiveDate),
    /// Thời điểm nhập kho trước lần xuất nguyên vật liệu cuối.
    CompletedBeforeLastIssue,
    /// Huỷ: còn nguyên vật liệu đã xuất chưa trả (mã hàng, lượng ròng).
    MaterialsNotReturned(Vec<(String, Decimal)>),
    /// Thùng: số thùng vượt số lượng / quá nhiều.
    InvalidPackageCount,
}

/// Giá trị điền sẵn cho hộp thoại hoàn thành.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionDefaults {
    pub production_type: ProductionType,
    pub shelf_life_months: Option<i32>,
    /// HSD sớm nhất của các lô bán thành phẩm đã xuất ròng cho lệnh.
    pub bulk_expiry_min: Option<NaiveDate>,
    pub mfg_date: NaiveDate,
    /// HSD tính theo `mfg_date`.
    pub expiry_date: Option<NaiveDate>,
    pub market_lot_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderWrite<T> {
    Done(T),
    NotFound,
    WrongStatus(ProductionOrderStatus),
    Rejected(Vec<OrderProblem>),
    /// Tồn không đủ (ghi sổ trả / huỷ trả).
    Shortfall(Vec<StockShortfall>),
    /// Vị trí đang kiểm kê (huỷ phiếu trả).
    BinsCounting(Vec<String>),
    ReservationNotFound,
    ReturnNotFound,
    ReturnWrongStatus(StockDocStatus),
}

pub trait ProductionOrderRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &ProductionOrderFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<ProductionOrderRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<ProductionOrderDetail>, RepoError>> + Send;

    /// Tình hình nguyên vật liệu theo hàng (mọi hàng có quản lý tồn, kể cả đủ). `None` = không
    /// có lệnh.
    fn materials_status(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<MaterialShortage>>, RepoError>> + Send;

    fn create(
        &self,
        order: NewProductionOrder,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    /// Chỉ lệnh nháp.
    fn update(
        &self,
        id: Uuid,
        patch: ProductionOrderPatch,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    /// Chỉ lệnh nháp.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<()>, RepoError>> + Send;

    /// DRAFT → RELEASED: BOM phải còn ACTIVE; chụp pha + định mức; giữ các dòng chỉ định rồi tự
    /// giữ theo FEFO hàng không theo lô. Báo phát lệnh (+ thiếu hàng nếu có).
    fn release(
        &self,
        id: Uuid,
        user_id: Uuid,
        reservations: Vec<ReservationRequest>,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ReserveOutcome>, RepoError>> + Send;

    /// Lệnh đang mở: giữ thêm như lúc phát lệnh.
    fn reserve(
        &self,
        id: Uuid,
        user_id: Uuid,
        reservations: Vec<ReservationRequest>,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ReserveOutcome>, RepoError>> + Send;

    /// Lệnh đang mở: nhả một dòng đang giữ.
    fn unreserve(
        &self,
        id: Uuid,
        reservation_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    /// Lệnh đang mở: lập + ghi sổ phiếu trả (`PRODUCTION_RETURN`).
    fn create_return(
        &self,
        id: Uuid,
        ret: NewProductionReturn,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    /// Lệnh đang mở: huỷ phiếu trả (đảo bút toán).
    fn cancel_return(
        &self,
        id: Uuid,
        return_id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    /// Giá trị điền sẵn khi hoàn thành (NSX vắng → hôm nay giờ VN). `None` = không có lệnh.
    fn completion_defaults(
        &self,
        id: Uuid,
        mfg_date: Option<NaiveDate>,
    ) -> impl Future<Output = Result<Option<CompletionDefaults>, RepoError>> + Send;

    /// IN_PROGRESS → COMPLETED: nhập lô ra (`PRODUCTION_IN`), nhả phần còn giữ. Lô cần QC →
    /// QUARANTINE + thông báo chờ kiểm nghiệm.
    fn complete(
        &self,
        id: Uuid,
        input: CompletionInput,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;

    /// RELEASED / IN_PROGRESS → CANCELLED: mọi nguyên vật liệu đã xuất phải đã trả / huỷ phiếu
    /// xuất; không còn phiếu xuất nháp; nhả phần còn giữ.
    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<OrderWrite<ProductionOrderDetail>, RepoError>> + Send;
}
