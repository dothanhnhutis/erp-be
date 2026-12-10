//! Tra cứu tồn kho / sổ kho / thẻ kho / nhập – xuất – tồn, lô nội bộ và lô NCC (kèm COA).
//!
//! Lô nội bộ chỉ sinh ra khi ghi sổ chứng từ (phiếu nhập, tồn đầu kỳ); ở đây chỉ đọc và gắn lô
//! NCC. Lô NCC + COA: object COA do application upload trước, repo ghi DB và xếp job outbox xoá
//! file cũ trong cùng transaction.

use chrono::NaiveDate;
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemType,
        lot_trace::{LotTrace, MarketLotDetail, MarketLotSummary, TraceDirection},
        stock::{
            BalanceRecord, LotDetail, LotRecord, LotReevaluation, LotStatus, MovementRecord,
            MovementType, PartialDate, QcAction, ReevaluationMethod, ReevaluationResult, StockCard,
            StockSummaryRow, VendorLotRecord,
        },
        warehouse::BinType,
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

/// Bút toán trừ quá tồn (lô, vị trí) — lớp chặn cuối khi chứng từ ghi đồng thời.
pub const CHK_STOCK_BALANCES_QTY: &str = "chk_stock_balances_qty";
/// Trigger sổ kho: hàng không quản lý tồn kho.
pub const CHK_INVENTORY_MOVEMENTS_STOCK_TRACKED: &str = "chk_inventory_movements_stock_tracked";
pub const UQ_VENDOR_LOTS_ITEM_VENDOR_CODE: &str = "uq_vendor_lots_item_vendor_code";
pub const CHK_VENDOR_LOTS_EXPIRY_AFTER_MFG: &str = "chk_vendor_lots_expiry_after_mfg";
/// Hẹn giờ xoá object COA cũ (giây), lâu hơn hạn của URL tải đã cấp.
pub const COA_DELETE_DELAY_SECS: u32 = 600;

// ---------------------------------------------------------------- sắp xếp

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BalanceSort {
    ItemCode,
    LotCode,
    /// Lô không có hạn luôn ở cuối.
    ExpiryDate,
    ReceivedAt,
    /// Mã kho, khu, vị trí.
    BinCode,
    QtyBase,
}

impl SortField for BalanceSort {
    fn default_order(self) -> SortOrder {
        match self {
            BalanceSort::QtyBase => SortOrder::Desc,
            _ => SortOrder::Asc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LotSort {
    LotCode,
    ItemCode,
    ReceivedAt,
    /// Lô không có hạn luôn ở cuối.
    ExpiryDate,
    QtyBase,
}

impl SortField for LotSort {
    fn default_order(self) -> SortOrder {
        match self {
            LotSort::ItemCode | LotSort::ExpiryDate => SortOrder::Asc,
            LotSort::LotCode | LotSort::ReceivedAt | LotSort::QtyBase => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorLotSort {
    VendorLotCode,
    ItemCode,
    /// Lô không có hạn luôn ở cuối.
    ExpiryDate,
    CreatedAt,
}

impl SortField for VendorLotSort {
    fn default_order(self) -> SortOrder {
        match self {
            VendorLotSort::CreatedAt => SortOrder::Desc,
            _ => SortOrder::Asc,
        }
    }
}

// ---------------------------------------------------------------- lọc

/// Tồn hiện tại. `q`: mã / tên hàng, mã lô, số lô NCC (đã trim).
#[derive(Debug, Clone)]
pub struct BalanceFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub zone_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub lot_status: Option<LotStatus>,
    pub bin_type: Option<BinType>,
    /// Chỉ lô hết hạn trước ngày này (gồm lô đã hết hạn).
    pub expires_before: Option<NaiveDate>,
    /// `false` (mặc định) = bỏ dòng tồn đã về 0.
    pub include_zero: bool,
    pub sort: Vec<SortKey<BalanceSort>>,
}

/// Sổ kho, mới nhất trước. Ngày tính theo giờ Việt Nam, cả 2 đầu.
#[derive(Debug, Clone, Default)]
pub struct MovementFilter {
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub movement_type: Option<MovementType>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

/// Phạm vi thẻ kho. Chuyển kho có cả 2 đầu nằm trong phạm vi = nội bộ → không tính nhập / xuất
/// (không có phạm vi: mọi phiếu chuyển; theo kho: chuyển giữa các vị trí trong kho đó).
#[derive(Debug, Clone, Copy, Default)]
pub struct StockScope {
    pub location_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
}

/// Thẻ kho `item_id` từ `from` tới `to` (giờ Việt Nam, cả 2 đầu).
#[derive(Debug, Clone, Copy)]
pub struct StockCardQuery {
    pub item_id: Uuid,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub scope: StockScope,
}

/// Hàng của lô + ngày (giờ Việt Nam) của bút toán đầu tiên; lô chưa có bút toán: ngày nhận lô.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LotSpan {
    pub item_id: Uuid,
    pub first_date: NaiveDate,
}

/// Nhập – xuất – tồn theo hàng hoá, sắp theo mã hàng. Bỏ hàng không có tồn đầu lẫn phát sinh.
#[derive(Debug, Clone)]
pub struct StockSummaryFilter {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    /// Mã / tên hàng (đã trim).
    pub q: Option<String>,
}

/// `q`: mã lô, mã / tên hàng, số lô NCC (đã trim).
#[derive(Debug, Clone)]
pub struct LotFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub status: Option<LotStatus>,
    pub vendor_lot_id: Option<Uuid>,
    /// `true` = còn tồn; `false` = đã hết.
    pub has_stock: Option<bool>,
    /// Chỉ lô đang có tồn ở loại vị trí này (vd TEMPORARY + RELEASED = chờ cất hàng).
    pub bin_type: Option<BinType>,
    pub expired: Option<bool>,
    pub sort: Vec<SortKey<LotSort>>,
}

/// `q`: số lô thị trường, mã / tên hàng (đã trim). `from` / `to`: ngày sản xuất của lô.
#[derive(Debug, Clone, Default)]
pub struct MarketLotFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

/// `q`: số lô NCC, nhà sản xuất, mã / tên hàng (đã trim).
#[derive(Debug, Clone)]
pub struct VendorLotFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
    pub has_coa: Option<bool>,
    pub expired: Option<bool>,
    pub sort: Vec<SortKey<VendorLotSort>>,
}

// ---------------------------------------------------------------- ghi

/// Văn bản đã trim, rỗng → `None`.
#[derive(Debug, Clone)]
pub struct NewVendorLot {
    pub item_id: Uuid,
    pub vendor_id: Option<Uuid>,
    pub vendor_lot_code: String,
    pub manufacturer: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    pub notes: Option<String>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị. Hàng hoá và NCC không đổi được.
#[derive(Debug, Clone, Default)]
pub struct VendorLotPatch {
    pub vendor_lot_code: Option<String>,
    pub manufacturer: Option<Option<String>>,
    pub mfg: Option<Option<PartialDate>>,
    pub expiry: Option<Option<PartialDate>>,
    pub notes: Option<Option<String>>,
}

impl VendorLotPatch {
    pub fn is_empty(&self) -> bool {
        self.vendor_lot_code.is_none()
            && self.manufacturer.is_none()
            && self.mfg.is_none()
            && self.expiry.is_none()
            && self.notes.is_none()
    }
}

/// File COA vừa upload xong lên bucket private, chờ ghi DB.
#[derive(Debug, Clone)]
pub struct NewCoaFile {
    pub file_id: Uuid,
    /// `vendor-lots/{vendor_lot_id}/coa`.
    pub destination: String,
    /// `{file_id}.{pdf|jpg}`.
    pub file_name: String,
    pub original_name: String,
    pub mime_type: &'static str,
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorLotWrite<T> {
    Done(T),
    NotFound,
    ItemNotFound,
    ItemInactive,
    /// Hàng không quản lý tồn kho (vd nước RO) không có lô.
    ItemUntracked,
    VendorNotFound,
    VendorInactive,
    /// Hàng không có trong danh sách hàng của NCC.
    ItemNotSupplied,
    /// Xoá: đã có lô nội bộ / dòng chứng từ dùng lô NCC này.
    InUse,
    /// Gỡ COA khi chưa có.
    NoCoa,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotWrite<T> {
    Done(T),
    NotFound,
    VendorLotNotFound,
    /// Lô NCC của hàng hoá khác.
    VendorLotOtherItem,
    /// Lô NCC của NCC khác NCC trên phiếu nhập.
    VendorLotOtherVendor,
    /// Lô đã qua QC (RELEASED / REJECTED) đang có lô NCC: không đổi / gỡ được.
    QcDone,
    /// Lô tự sản xuất: không gắn lô NCC (NSX / HSD là của chính lô).
    ProducedLot,
    /// Lô đã gia hạn HSD qua đánh giá lại: không đổi / gỡ lô NCC.
    ExpiryExtended,
}

/// Kết quả sửa NSX / HSD / số lô thị trường của lô tự sản xuất.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotEditWrite<T> {
    Done(T),
    NotFound,
    /// Chỉ lô tự sản xuất (lô mua về: sửa ở lô NCC).
    NotProduced,
    /// HSD không sau NSX.
    ExpiryNotAfterMfg,
    /// NSX sau ngày nhập kho của lô.
    MfgAfterReceived(NaiveDate),
    /// Lô từ lệnh chiết rót: HSD sau HSD sớm nhất của lô bán thành phẩm đã dùng.
    ExpiryAfterBulk(NaiveDate),
    /// Đã có phiếu xuất bán ghi sổ từ lô → không đổi số lô thị trường.
    AlreadySold,
}

/// Kết quả duyệt / loại / tạm giữ lô.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotQcWrite<T> {
    Done(T),
    NotFound,
    /// Thao tác không làm được từ trạng thái hiện tại (vd duyệt lô đã duyệt).
    WrongStatus(LotStatus),
    /// Duyệt hàng quản lý theo lô: chưa gắn lô NCC.
    VendorLotMissing,
    /// Duyệt hàng quản lý theo lô: lô NCC chưa có COA.
    CoaMissing,
    /// Duyệt: lô đã hết hạn (ngày hết hạn theo lô NCC).
    Expired(PartialDate),
}

/// Một lần đánh giá lại đã qua kiểm tra dữ liệu ở application (ngày, cách, ghi chú).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReevaluation {
    /// Lô chính đứng đầu; các lô sau áp chung (cùng hàng, cùng lô NCC). Không trùng.
    pub lot_ids: Vec<Uuid>,
    pub method: ReevaluationMethod,
    pub lab_name: Option<String>,
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub result: ReevaluationResult,
    pub new_expiry_date: Option<NaiveDate>,
    pub new_retest_date: Option<NaiveDate>,
    pub notes: Option<String>,
}

/// Kết quả ghi đánh giá lại. Lỗi theo từng lô kèm mã lô để báo rõ lô nào sai.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReevaluationWrite<T> {
    Done(T),
    /// Lô chính không tồn tại.
    NotFound,
    /// Lô áp chung không tồn tại.
    OtherLotNotFound(Uuid),
    /// Lô không ở trạng thái đánh giá lại được (chờ kiểm nghiệm lại / chờ QC đã hết hạn).
    WrongStatus {
        lot_code: String,
        status: LotStatus,
    },
    /// Cách "COA NCC" cho lô tự sản xuất / lô không gắn lô NCC.
    NoVendorLot {
        lot_code: String,
    },
    /// Lô áp chung khác hàng / khác lô NCC với lô chính.
    NotSameVendorLot {
        lot_code: String,
    },
    /// Lô đã hết hạn mà không có HSD mới.
    ExpiryRequired {
        lot_code: String,
        expiry: PartialDate,
    },
    /// HSD mới không sau HSD hiện tại.
    ExpiryNotExtended {
        lot_code: String,
        expiry: PartialDate,
    },
    /// Giữ HSD cũ nhưng ngày kiểm lại không trước HSD đó.
    RetestNotBeforeExpiry {
        lot_code: String,
        expiry: PartialDate,
    },
    /// Lô chờ QC (chưa từng duyệt), hàng quản lý theo lô: chưa gắn lô NCC.
    VendorLotMissing {
        lot_code: String,
    },
    /// Lô chờ QC (chưa từng duyệt), hàng quản lý theo lô: lô NCC chưa có COA.
    CoaMissing {
        lot_code: String,
    },
}

// ---------------------------------------------------------------- trait

pub trait StockQueryRepo: Send + Sync {
    fn balances(
        &self,
        filter: &BalanceFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<BalanceRecord>, RepoError>> + Send;

    fn movements(
        &self,
        filter: &MovementFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<MovementRecord>, RepoError>> + Send;

    /// `None` nếu hàng hoá không tồn tại. Dòng theo thời điểm nghiệp vụ tăng dần.
    fn stock_card(
        &self,
        query: StockCardQuery,
        page: PageRequest,
    ) -> impl Future<Output = Result<Option<StockCard>, RepoError>> + Send;

    fn summary(
        &self,
        filter: &StockSummaryFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockSummaryRow>, RepoError>> + Send;

    /// Phạm vi thẻ kho của một lô (`None` = lô không tồn tại).
    fn lot_span(
        &self,
        lot_id: Uuid,
    ) -> impl Future<Output = Result<Option<LotSpan>, RepoError>> + Send;
}

pub trait LotRepo: Send + Sync {
    fn list(
        &self,
        filter: &LotFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<LotRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<LotDetail>, RepoError>> + Send;

    /// Gắn (`Some`) / gỡ (`None`) lô NCC. Khoá lô `FOR UPDATE`.
    /// - Lô NCC phải cùng hàng hoá; có NCC thì phải trùng NCC của phiếu nhập tạo ra lô.
    /// - Lô đã qua QC chỉ được gắn lần đầu, không đổi / gỡ.
    fn set_vendor_lot(
        &self,
        lot_id: Uuid,
        vendor_lot_id: Option<Uuid>,
        actor: &str,
    ) -> impl Future<Output = Result<LotWrite<LotDetail>, RepoError>> + Send;

    /// Duyệt / loại / tạm giữ. Một transaction: khoá lô `FOR UPDATE` (+ lô NCC `FOR SHARE`) →
    /// kiểm luật → đổi trạng thái + người / thời điểm + `qc_notes` → ghi `lot_status_events` →
    /// xếp job thông báo (`LOT_RELEASED` / `LOT_REJECTED` / `LOT_QC_PENDING`).
    /// - Duyệt: hàng quản lý theo lô phải có lô NCC kèm COA; lô chưa hết hạn. Ngày kiểm lại của
    ///   lô = `retest_date` (vắng = không có). Loại / tạm giữ giữ nguyên ngày kiểm lại.
    /// - Khoá lô `FOR UPDATE` → chạy nối tiếp với phiếu chuyển kho đang ghi sổ (khoá lô `FOR SHARE`).
    fn change_status(
        &self,
        lot_id: Uuid,
        action: QcAction,
        user_id: Uuid,
        notes: Option<String>,
        retest_date: Option<NaiveDate>,
        actor: &str,
    ) -> impl Future<Output = Result<LotQcWrite<LotDetail>, RepoError>> + Send;

    /// Đặt / bỏ ngày kiểm lại của lô đã duyệt (khoá lô `FOR UPDATE`). Lô khác RELEASED →
    /// `WrongStatus`. Không ghi hồ sơ QC (không đổi trạng thái); audit log của `lots` ghi lại.
    fn set_retest_date(
        &self,
        lot_id: Uuid,
        retest_date: Option<NaiveDate>,
        actor: &str,
    ) -> impl Future<Output = Result<LotQcWrite<LotDetail>, RepoError>> + Send;

    /// Lô tự sản xuất: sửa NSX / HSD (khoá lô `FOR UPDATE`). HSD vắng = không có hạn.
    fn set_dates(
        &self,
        lot_id: Uuid,
        mfg_date: NaiveDate,
        expiry_date: Option<NaiveDate>,
        actor: &str,
    ) -> impl Future<Output = Result<LotEditWrite<LotDetail>, RepoError>> + Send;

    /// Lô tự sản xuất: đặt / bỏ số lô thị trường, chỉ khi chưa xuất bán.
    fn set_market_lot_code(
        &self,
        lot_id: Uuid,
        market_lot_code: Option<String>,
        actor: &str,
    ) -> impl Future<Output = Result<LotEditWrite<LotDetail>, RepoError>> + Send;

    /// Truy vết lô qua lệnh sản xuất (`None` = lô không tồn tại). Mọi truy vấn chạy trong một
    /// transaction `REPEATABLE READ READ ONLY` nên thấy cùng một trạng thái dữ liệu. Xem
    /// [`crate::entities::lot_trace`].
    fn trace(
        &self,
        lot_id: Uuid,
        direction: TraceDirection,
    ) -> impl Future<Output = Result<Option<LotTrace>, RepoError>> + Send;

    /// Số lô thị trường gom theo (số, hàng); mới sản xuất trước.
    fn market_lots(
        &self,
        filter: &MarketLotFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<MarketLotSummary>, RepoError>> + Send;

    /// Chi tiết một số lô thị trường (`item_id` trống = mọi hàng dùng số này); `None` = không có
    /// lô nào. Chạy trong một transaction `REPEATABLE READ READ ONLY`.
    fn market_lot(
        &self,
        code: &str,
        item_id: Option<Uuid>,
    ) -> impl Future<Output = Result<Option<MarketLotDetail>, RepoError>> + Send;
}

pub trait VendorLotRepo: Send + Sync {
    fn list(
        &self,
        filter: &VendorLotFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<VendorLotRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<VendorLotRecord>, RepoError>> + Send;

    /// Hàng hoá đang bật + có quản lý tồn kho; NCC (nếu có) đang bật và có hàng này trong danh
    /// sách. Trùng (hàng, NCC, số lô) → `UniqueViolation(UQ_VENDOR_LOTS_ITEM_VENDOR_CODE)`.
    fn create(
        &self,
        lot: NewVendorLot,
        actor: &str,
    ) -> impl Future<Output = Result<VendorLotWrite<VendorLotRecord>, RepoError>> + Send;

    /// Hạn trước ngày sản xuất → `CheckViolation(CHK_VENDOR_LOTS_EXPIRY_AFTER_MFG)`.
    fn update(
        &self,
        id: Uuid,
        patch: VendorLotPatch,
        actor: &str,
    ) -> impl Future<Output = Result<VendorLotWrite<VendorLotRecord>, RepoError>> + Send;

    /// Chỉ khi chưa được dùng; gỡ luôn COA (xoá mềm `files` + hẹn xoá object).
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<VendorLotWrite<()>, RepoError>> + Send;

    /// Gắn COA mới; COA cũ (nếu có) bị xoá mềm + hẹn xoá object sau [`COA_DELETE_DELAY_SECS`].
    /// `uploader` = `files.uploaded_by` (và người ghi audit).
    fn attach_coa(
        &self,
        id: Uuid,
        coa: NewCoaFile,
        uploader: Uuid,
    ) -> impl Future<Output = Result<VendorLotWrite<VendorLotRecord>, RepoError>> + Send;

    fn remove_coa(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<VendorLotWrite<VendorLotRecord>, RepoError>> + Send;
}

pub trait LotReevaluationRepo: Send + Sync {
    /// Chốt kết quả đánh giá lại cho một hay nhiều lô, một transaction: khoá các lô `FOR UPDATE`
    /// (theo id) → kiểm trạng thái / HSD / lô NCC → ghi `files` (file bằng chứng đã upload) →
    /// mỗi lô một dòng `lot_reevaluations` → đổi trạng thái (đạt: duyệt + HSD / ngày kiểm lại
    /// mới; không đạt: loại) → `lot_status_events` → thông báo. Trả chi tiết lô chính.
    fn reevaluate(
        &self,
        input: NewReevaluation,
        file: NewCoaFile,
        user_id: Uuid,
    ) -> impl Future<Output = Result<ReevaluationWrite<LotDetail>, RepoError>> + Send;

    /// Một lần đánh giá lại của lô (`None` = không có / thuộc lô khác).
    fn find_reevaluation(
        &self,
        lot_id: Uuid,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<LotReevaluation>, RepoError>> + Send;
}
