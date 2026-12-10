//! Lô NCC (theo COA), lô nội bộ, tồn kho theo (lô, bin) và sổ kho — phần đọc + lô NCC.
//!
//! - Mọi số lượng `*_base` tính theo đơn vị chính của hàng hoá; giá trị tính bằng VND.
//! - Hạn dùng: lô hết hạn TỪ ngày `expiry` (hạn dạng tháng: từ ngày 01 của tháng đó).

use std::fmt;

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef, purchase_order::UserRef, vendor::VendorRef, warehouse::BinType,
        warehouse::ParentRef,
    },
    errors::DomainError,
};

// ---------------------------------------------------------------- ngày theo độ chính xác

/// Độ chính xác của ngày in trên COA / bao bì (khớp CHECK `chk_vendor_lots_*_date`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DatePrecision {
    Day,
    /// Chỉ có tháng / năm: lưu ngày 01.
    Month,
}

impl DatePrecision {
    pub fn as_str(self) -> &'static str {
        match self {
            DatePrecision::Day => "DAY",
            DatePrecision::Month => "MONTH",
        }
    }
}

impl std::str::FromStr for DatePrecision {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "DAY" => Ok(DatePrecision::Day),
            "MONTH" => Ok(DatePrecision::Month),
            other => Err(DomainError::InvalidDatePrecision(other.to_owned())),
        }
    }
}

/// Ngày sản xuất / hạn dùng: `YYYY-MM-DD` hoặc `YYYY-MM` (lưu ngày 01 + [`DatePrecision::Month`]).
/// JSON là chuỗi đúng dạng người dùng nhập; trả về cũng đúng dạng đó.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PartialDate {
    date: NaiveDate,
    precision: DatePrecision,
}

impl PartialDate {
    /// Dạng tháng phải là ngày 01.
    pub fn new(date: NaiveDate, precision: DatePrecision) -> Result<Self, DomainError> {
        if precision == DatePrecision::Month && date.day() != 1 {
            return Err(DomainError::InvalidPartialDate(date.to_string()));
        }
        Ok(Self { date, precision })
    }

    pub fn date(self) -> NaiveDate {
        self.date
    }

    pub fn precision(self) -> DatePrecision {
        self.precision
    }

    /// `YYYY-MM-DD` hoặc `YYYY-MM` (năm 4 chữ số).
    pub fn parse(s: &str) -> Result<Self, DomainError> {
        let invalid = || DomainError::InvalidPartialDate(s.to_owned());
        let s = s.trim();
        match s.len() {
            10 => NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .map(|date| Self {
                    date,
                    precision: DatePrecision::Day,
                })
                .map_err(|_| invalid()),
            7 => NaiveDate::parse_from_str(&format!("{s}-01"), "%Y-%m-%d")
                .map(|date| Self {
                    date,
                    precision: DatePrecision::Month,
                })
                .map_err(|_| invalid()),
            _ => Err(invalid()),
        }
    }
}

impl fmt::Display for PartialDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.precision {
            DatePrecision::Day => write!(f, "{}", self.date.format("%Y-%m-%d")),
            DatePrecision::Month => write!(f, "{}", self.date.format("%Y-%m")),
        }
    }
}

impl Serialize for PartialDate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PartialDate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        PartialDate::parse(&raw).map_err(|_| {
            serde::de::Error::custom("ngày phải có dạng YYYY-MM-DD hoặc YYYY-MM (vd 2027-06)")
        })
    }
}

// ---------------------------------------------------------------- trạng thái / loại

/// Trạng thái chất lượng của lô (khớp CHECK `chk_lots_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LotStatus {
    /// Chờ QC, nằm ở vị trí tạm trữ.
    Quarantine,
    /// QC đạt (hoặc hàng không cần QC): được xuất sản xuất / bán.
    Released,
    /// QC không đạt: trả NCC / huỷ.
    Rejected,
    /// Chờ kiểm nghiệm lại: lô đã duyệt tới ngày kiểm lại (worker tự chuyển) hoặc QC chủ động
    /// kiểm lại. Nằm nguyên vị trí bảo quản, khoá bằng trạng thái: không xuất SX / bán.
    Retest,
}

impl LotStatus {
    pub const ALL: [LotStatus; 4] = [
        LotStatus::Quarantine,
        LotStatus::Released,
        LotStatus::Rejected,
        LotStatus::Retest,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LotStatus::Quarantine => "QUARANTINE",
            LotStatus::Released => "RELEASED",
            LotStatus::Rejected => "REJECTED",
            LotStatus::Retest => "RETEST",
        }
    }
}

impl std::str::FromStr for LotStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        LotStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidLotStatus(s.to_owned()))
    }
}

/// Thao tác QC trên lô (quyền `LOT_QC`) — cách DUY NHẤT đổi trạng thái lô sau khi tạo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QcAction {
    /// Chờ QC → đạt.
    Release,
    /// Chờ QC / đã duyệt (kiểm lại không đạt) → không đạt.
    Reject,
    /// Đã duyệt / không đạt → chờ QC (khiếu nại, cần kiểm lại).
    Hold,
    /// Đã duyệt → chờ kiểm nghiệm lại (định kỳ, trước ngày kiểm lại hoặc khi tới ngày).
    Retest,
}

impl QcAction {
    pub fn target(self) -> LotStatus {
        match self {
            QcAction::Release => LotStatus::Released,
            QcAction::Reject => LotStatus::Rejected,
            QcAction::Hold => LotStatus::Quarantine,
            QcAction::Retest => LotStatus::Retest,
        }
    }

    /// Lô đang ở `from` có làm được thao tác này không. Lô không đạt muốn duyệt lại phải
    /// tạm giữ (về chờ QC) trước — để có một lần kiểm lại được ghi nhận. Lô đang chờ kiểm
    /// nghiệm lại không tạm giữ được (đã đang chờ QC): duyệt hoặc loại.
    pub fn allowed_from(self, from: LotStatus) -> bool {
        match self {
            QcAction::Release => matches!(from, LotStatus::Quarantine | LotStatus::Retest),
            QcAction::Reject => from != LotStatus::Rejected,
            QcAction::Hold => matches!(from, LotStatus::Released | LotStatus::Rejected),
            QcAction::Retest => from == LotStatus::Released,
        }
    }

    /// Bắt buộc ghi lý do (loại, tạm giữ); duyệt / kiểm lại thì tuỳ chọn.
    pub fn notes_required(self) -> bool {
        matches!(self, QcAction::Reject | QcAction::Hold)
    }
}

/// Vị trí ĐẾN của phiếu chuyển kho theo trạng thái QC của lô (đóng luồng QC):
/// chờ QC → tạm trữ; đã duyệt → bảo quản; không đạt → hàng trả về / loại bỏ; chờ kiểm
/// nghiệm lại → bảo quản (nằm nguyên chỗ) hoặc tạm trữ.
pub fn transfer_bin_allowed(status: LotStatus, bin_type: BinType) -> bool {
    match status {
        LotStatus::Quarantine => bin_type == BinType::Temporary,
        LotStatus::Released => bin_type == BinType::Preservation,
        LotStatus::Rejected => matches!(bin_type, BinType::Returns | BinType::Disposal),
        LotStatus::Retest => matches!(bin_type, BinType::Preservation | BinType::Temporary),
    }
}

/// Một dòng hồ sơ QC của lô (`lot_status_events`, chỉ ghi thêm).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotStatusEvent {
    pub id: Uuid,
    /// `None` = lô được tạo (ghi sổ phiếu nhập / tồn đầu kỳ) hoặc khởi tạo lại.
    pub from_status: Option<LotStatus>,
    pub to_status: LotStatus,
    pub notes: Option<String>,
    /// `None` = hệ thống (worker tự chuyển lô tới ngày kiểm lại sang chờ kiểm nghiệm lại).
    pub created_by: Option<UserRef>,
    pub created_at: DateTime<Utc>,
}

/// Cách đánh giá lại lô (khớp CHECK `chk_lot_reevaluations_method`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReevaluationMethod {
    /// COA mới / thư gia hạn của NCC (chỉ lô mua về).
    VendorCoa,
    /// Nhà máy tự kiểm nghiệm.
    InHouse,
    /// Gửi mẫu tới nơi kiểm nghiệm bên ngoài.
    ExternalLab,
}

impl ReevaluationMethod {
    pub const ALL: [ReevaluationMethod; 3] = [
        ReevaluationMethod::VendorCoa,
        ReevaluationMethod::InHouse,
        ReevaluationMethod::ExternalLab,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ReevaluationMethod::VendorCoa => "VENDOR_COA",
            ReevaluationMethod::InHouse => "IN_HOUSE",
            ReevaluationMethod::ExternalLab => "EXTERNAL_LAB",
        }
    }
}

impl std::str::FromStr for ReevaluationMethod {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ReevaluationMethod::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidReevaluation(s.to_owned()))
    }
}

/// Kết quả đánh giá lại (khớp CHECK `chk_lot_reevaluations_result`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReevaluationResult {
    /// Đạt → lô được duyệt lại (kèm HSD / ngày kiểm lại mới nếu có).
    Pass,
    /// Không đạt → lô bị loại.
    Fail,
}

impl ReevaluationResult {
    pub fn as_str(self) -> &'static str {
        match self {
            ReevaluationResult::Pass => "PASS",
            ReevaluationResult::Fail => "FAIL",
        }
    }

    /// Trạng thái lô sau khi chốt.
    pub fn target(self) -> LotStatus {
        match self {
            ReevaluationResult::Pass => LotStatus::Released,
            ReevaluationResult::Fail => LotStatus::Rejected,
        }
    }
}

impl std::str::FromStr for ReevaluationResult {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "PASS" => Ok(ReevaluationResult::Pass),
            "FAIL" => Ok(ReevaluationResult::Fail),
            _ => Err(DomainError::InvalidReevaluation(s.to_owned())),
        }
    }
}

/// Lô ở trạng thái này có được đánh giá lại không: đang chờ kiểm nghiệm lại, hoặc đang chờ QC
/// mà đã hết hạn (không duyệt thường được).
pub fn reevaluation_allowed(status: LotStatus, expired: bool) -> bool {
    match status {
        LotStatus::Retest => true,
        LotStatus::Quarantine => expired,
        LotStatus::Released | LotStatus::Rejected => false,
    }
}

/// Một lần đánh giá lại lô (`lot_reevaluations`, chỉ ghi thêm).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotReevaluation {
    pub id: Uuid,
    pub lot_id: Uuid,
    pub method: ReevaluationMethod,
    pub lab_name: Option<String>,
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub result: ReevaluationResult,
    /// HSD hiệu lực trước khi đánh giá lại (hạn dạng tháng lưu ngày 01).
    pub old_expiry_date: Option<NaiveDate>,
    /// `None` = giữ HSD cũ (hoặc không đạt).
    pub new_expiry_date: Option<NaiveDate>,
    pub new_retest_date: Option<NaiveDate>,
    /// File bằng chứng (tải qua `GET /lots/{lot_id}/reevaluations/{id}/file`).
    pub file: CoaFile,
    pub notes: Option<String>,
    pub created_by: UserRef,
    pub created_at: DateTime<Utc>,
}

/// Loại bút toán sổ kho (khớp CHECK `chk_inventory_movements_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MovementType {
    Opening,
    Receipt,
    TransferOut,
    TransferIn,
    Issue,
    ReturnOut,
    Scrap,
    Adjustment,
    /// Nhập lô ra của lệnh sản xuất.
    ProductionIn,
    /// Trả vật tư thừa của lệnh sản xuất về kho.
    ProductionReturn,
    /// Điều chỉnh giá vốn lô theo hoá đơn NCC: CHỈ có giá trị (lượng 0) — chênh lệch của phần
    /// còn tồn ở (lô, vị trí).
    CostAdjustment,
}

impl MovementType {
    pub const ALL: [MovementType; 11] = [
        MovementType::Opening,
        MovementType::Receipt,
        MovementType::TransferOut,
        MovementType::TransferIn,
        MovementType::Issue,
        MovementType::ReturnOut,
        MovementType::Scrap,
        MovementType::Adjustment,
        MovementType::ProductionIn,
        MovementType::ProductionReturn,
        MovementType::CostAdjustment,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MovementType::Opening => "OPENING",
            MovementType::Receipt => "RECEIPT",
            MovementType::TransferOut => "TRANSFER_OUT",
            MovementType::TransferIn => "TRANSFER_IN",
            MovementType::Issue => "ISSUE",
            MovementType::ReturnOut => "RETURN_OUT",
            MovementType::Scrap => "SCRAP",
            MovementType::Adjustment => "ADJUSTMENT",
            MovementType::ProductionIn => "PRODUCTION_IN",
            MovementType::ProductionReturn => "PRODUCTION_RETURN",
            MovementType::CostAdjustment => "COST_ADJUSTMENT",
        }
    }
}

impl std::str::FromStr for MovementType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        MovementType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidMovementType(s.to_owned()))
    }
}

/// Loại chứng từ sinh bút toán.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StockDocKind {
    /// Tồn đầu kỳ (`stock_openings`).
    Opening,
    GoodsReceipt,
    Transfer,
    Issue,
    Count,
    Adjustment,
    /// Phiếu nhập thành phẩm (`production_receipts`).
    ProductionReceipt,
    /// Phiếu trả vật tư thừa của lệnh sản xuất (`production_returns`).
    ProductionReturn,
    /// Hoá đơn NCC gây ra điều chỉnh giá vốn (`vendor_invoices`).
    VendorInvoice,
}

impl StockDocKind {
    pub const ALL: [StockDocKind; 9] = [
        StockDocKind::Opening,
        StockDocKind::GoodsReceipt,
        StockDocKind::Transfer,
        StockDocKind::Issue,
        StockDocKind::Count,
        StockDocKind::Adjustment,
        StockDocKind::ProductionReceipt,
        StockDocKind::ProductionReturn,
        StockDocKind::VendorInvoice,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StockDocKind::Opening => "OPENING",
            StockDocKind::GoodsReceipt => "GOODS_RECEIPT",
            StockDocKind::Transfer => "TRANSFER",
            StockDocKind::Issue => "ISSUE",
            StockDocKind::Count => "COUNT",
            StockDocKind::Adjustment => "ADJUSTMENT",
            StockDocKind::ProductionReceipt => "PRODUCTION_RECEIPT",
            StockDocKind::ProductionReturn => "PRODUCTION_RETURN",
            StockDocKind::VendorInvoice => "VENDOR_INVOICE",
        }
    }
}

impl std::str::FromStr for StockDocKind {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        StockDocKind::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidStockDocKind(s.to_owned()))
    }
}

/// Chứng từ (đầu phiếu) của một bút toán / nguồn của một lô.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockDocRef {
    pub kind: StockDocKind,
    pub id: Uuid,
    pub number: String,
}

/// Trạng thái chứng từ kho (khớp CHECK `chk_*_status` của tồn đầu kỳ, phiếu nhập, chuyển kho,
/// xuất kho, điều chỉnh). Khác trạng thái QC của lô.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StockDocStatus {
    /// Nháp: sửa được, xoá được; chưa ghi sổ.
    Draft,
    /// Đã ghi sổ: chỉ huỷ được (bằng bút toán đảo).
    Posted,
    Cancelled,
}

impl StockDocStatus {
    pub const ALL: [StockDocStatus; 3] = [
        StockDocStatus::Draft,
        StockDocStatus::Posted,
        StockDocStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StockDocStatus::Draft => "DRAFT",
            StockDocStatus::Posted => "POSTED",
            StockDocStatus::Cancelled => "CANCELLED",
        }
    }
}

impl std::str::FromStr for StockDocStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        StockDocStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidStockDocStatus(s.to_owned()))
    }
}

/// Tồn tại một (lô, vị trí) không đủ để ghi sổ / huỷ chứng từ (hàng đã xuất / chuyển bớt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockShortfall {
    pub item_code: String,
    pub lot_code: String,
    /// `kho/khu/vị trí`.
    pub bin_path: String,
    /// Lượng cần trừ (đơn vị chính).
    pub needed_qty_base: Decimal,
    /// Tồn hiện có.
    pub available_qty_base: Decimal,
}

// ---------------------------------------------------------------- lô NCC

/// File COA của lô NCC (bucket private).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoaFile {
    pub file_id: Uuid,
    /// Key trong bucket private.
    pub key: String,
    /// Tên file khi tải về (đuôi đã khớp `mime_type`).
    pub original_name: String,
    pub mime_type: String,
    pub size: i64,
    pub uploaded_by: UserRef,
    pub uploaded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorLotRecord {
    pub id: Uuid,
    pub item: ItemRef,
    /// `None` = mua trực tiếp / tiểu ngạch, không có NCC trong danh mục.
    pub vendor: Option<VendorRef>,
    pub vendor_lot_code: String,
    pub manufacturer: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    /// Đã tới ngày hết hạn (giờ Việt Nam).
    pub is_expired: bool,
    pub coa: Option<CoaFile>,
    pub notes: Option<String>,
    /// Số lô nội bộ đang gắn lô NCC này.
    pub lot_count: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Lô NCC gắn kèm lô nội bộ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorLotRef {
    pub id: Uuid,
    pub vendor_lot_code: String,
    pub vendor: Option<VendorRef>,
    pub manufacturer: Option<String>,
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    pub has_coa: bool,
}

// ---------------------------------------------------------------- lô nội bộ + tồn

/// Vị trí (bin) kèm khu vực + kho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockBinRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub bin_type: BinType,
    pub zone: ParentRef,
    pub location: ParentRef,
    /// Vị trí, khu vực và kho đều đang bật.
    pub is_usable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotRecord {
    pub id: Uuid,
    pub lot_code: String,
    pub item: ItemRef,
    pub vendor_lot: Option<VendorLotRef>,
    pub status: LotStatus,
    /// Giá vốn / 1 đơn vị chính (VND), gồm chi phí mua phân bổ.
    pub unit_cost_vnd: Decimal,
    pub received_at: DateTime<Utc>,
    pub released_at: Option<DateTime<Utc>>,
    pub released_by: Option<UserRef>,
    pub rejected_at: Option<DateTime<Utc>>,
    pub rejected_by: Option<UserRef>,
    pub qc_notes: Option<String>,
    /// Ngày kiểm lại do QC đặt lúc duyệt; quá ngày chỉ cảnh báo, không chặn xuất.
    pub retest_date: Option<NaiveDate>,
    /// Ngày sản xuất của lô tự sản xuất (lô mua về: xem lô NCC).
    pub mfg_date: Option<NaiveDate>,
    /// Hạn dùng: của lô tự sản xuất, không thì theo lô NCC.
    pub expiry: Option<PartialDate>,
    pub is_expired: bool,
    /// HSD đã được gia hạn qua đánh giá lại (`expiry` là HSD mới; HSD gốc: lô NCC / lần đánh
    /// giá lại đầu tiên).
    pub expiry_extended: bool,
    /// Lệnh sản xuất ra lô (lô tự sản xuất).
    pub production_order_id: Option<Uuid>,
    /// Số lô thị trường (lô tự sản xuất; nhiều lô dùng chung).
    pub market_lot_code: Option<String>,
    /// Tổng tồn mọi vị trí.
    pub qty_base: Decimal,
    /// Chứng từ tạo ra lô (phiếu nhập / tồn đầu kỳ / nhập thành phẩm).
    pub source: Option<StockDocRef>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Tồn của một lô tại một vị trí.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotBalance {
    pub bin: StockBinRef,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotDetail {
    pub lot: LotRecord,
    /// Chỉ vị trí còn tồn, theo mã kho / khu / vị trí.
    pub balances: Vec<LotBalance>,
    /// Hồ sơ QC, cũ nhất trước.
    pub qc_events: Vec<LotStatusEvent>,
    /// Các lần đánh giá lại, cũ nhất trước.
    pub reevaluations: Vec<LotReevaluation>,
}

/// Lô rút gọn trong dòng tồn / sổ kho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotSummary {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
    pub vendor_lot_code: Option<String>,
    pub expiry: Option<PartialDate>,
    pub is_expired: bool,
    pub received_at: DateTime<Utc>,
}

/// Một dòng tồn hiện tại (lô, vị trí).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceRecord {
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    pub qty_base: Decimal,
    /// Đang giữ cho lệnh sản xuất (chứng từ khác không lấy được phần này).
    pub reserved_qty_base: Decimal,
    pub unit_cost_vnd: Decimal,
    pub value_vnd: Decimal,
    pub updated_at: DateTime<Utc>,
}

// ---------------------------------------------------------------- sổ kho

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovementRecord {
    pub id: Uuid,
    pub movement_type: MovementType,
    pub movement_at: DateTime<Utc>,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    /// Dương = nhập, âm = xuất.
    pub qty_base: Decimal,
    pub unit_cost_vnd: Decimal,
    pub value_vnd: Decimal,
    pub document: StockDocRef,
    /// Bút toán đảo: trỏ bút toán gốc.
    pub reverses_movement_id: Option<Uuid>,
    pub created_by: UserRef,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Một dòng thẻ kho: bút toán + số nhập / xuất + tồn luỹ kế sau bút toán.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCardEntry {
    pub movement: MovementRecord,
    /// Bút toán đảo của phiếu nhập → nhập âm (không thành xuất).
    pub in_qty: Decimal,
    pub out_qty: Decimal,
    pub in_value: Decimal,
    pub out_value: Decimal,
    /// Bút toán điều chỉnh giá (lượng 0): chênh lệch giá trị; dòng khác = 0.
    pub adjust_value: Decimal,
    pub balance_qty: Decimal,
    pub balance_value: Decimal,
}

/// Số tổng nhập – xuất – tồn trong kỳ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StockTotals {
    pub opening_qty: Decimal,
    pub opening_value: Decimal,
    pub in_qty: Decimal,
    pub in_value: Decimal,
    pub out_qty: Decimal,
    pub out_value: Decimal,
    /// Tổng điều chỉnh giá vốn trong kỳ (không có lượng).
    pub adjust_value: Decimal,
    pub closing_qty: Decimal,
    /// = đầu kỳ + nhập − xuất + điều chỉnh giá.
    pub closing_value: Decimal,
}

/// Thẻ kho của một hàng hoá trong khoảng ngày (dòng được phân trang).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCard {
    pub item: ItemRef,
    pub totals: StockTotals,
    pub entries: Vec<StockCardEntry>,
    /// Tổng số dòng trong khoảng ngày.
    pub entry_count: u64,
}

/// Một dòng báo cáo nhập – xuất – tồn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockSummaryRow {
    pub item: ItemRef,
    pub totals: StockTotals,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn partial_date_parses_both_forms_and_round_trips() {
        let day = PartialDate::parse("2027-06-15").unwrap();
        assert_eq!(day.precision(), DatePrecision::Day);
        assert_eq!(day.to_string(), "2027-06-15");

        let month = PartialDate::parse(" 2027-06 ").unwrap();
        assert_eq!(month.precision(), DatePrecision::Month);
        assert_eq!(month.date(), NaiveDate::from_ymd_opt(2027, 6, 1).unwrap());
        assert_eq!(month.to_string(), "2027-06");
        assert_eq!(serde_json::to_value(month).unwrap(), "2027-06");
        assert_eq!(
            serde_json::from_value::<PartialDate>("2027-06".into()).unwrap(),
            month
        );

        for bad in ["2027-13", "2027-6", "27-06-01", "2027-02-30", "", "2027/06"] {
            assert!(PartialDate::parse(bad).is_err(), "{bad}");
        }
        let jun15 = NaiveDate::from_ymd_opt(2027, 6, 15).unwrap();
        assert!(PartialDate::new(jun15, DatePrecision::Month).is_err());
        assert!(PartialDate::new(jun15, DatePrecision::Day).is_ok());
    }

    #[test]
    fn enums_round_trip_through_str_and_serde() {
        for t in LotStatus::ALL {
            assert_eq!(LotStatus::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for t in MovementType::ALL {
            assert_eq!(MovementType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for t in StockDocKind::ALL {
            assert_eq!(StockDocKind::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for t in StockDocStatus::ALL {
            assert_eq!(StockDocStatus::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
        }
        for p in [DatePrecision::Day, DatePrecision::Month] {
            assert_eq!(DatePrecision::from_str(p.as_str()).unwrap(), p);
        }
        assert!(StockDocStatus::from_str("COUNTING").is_err());
        assert!(LotStatus::from_str("released").is_err());
        assert!(MovementType::from_str("PRODUCTION").is_err());
    }

    #[test]
    fn qc_actions_follow_the_status_graph() {
        use LotStatus::*;
        let from = |a: QcAction| {
            LotStatus::ALL
                .into_iter()
                .filter(|s| a.allowed_from(*s))
                .collect::<Vec<_>>()
        };
        assert_eq!(from(QcAction::Release), [Quarantine, Retest]);
        assert_eq!(from(QcAction::Reject), [Quarantine, Released, Retest]);
        assert_eq!(from(QcAction::Hold), [Released, Rejected]);
        assert_eq!(from(QcAction::Retest), [Released]);
        for a in [
            QcAction::Release,
            QcAction::Reject,
            QcAction::Hold,
            QcAction::Retest,
        ] {
            // Không bao giờ "đổi" sang chính trạng thái đang có.
            assert!(!a.allowed_from(a.target()));
        }
        assert!(!QcAction::Release.notes_required() && !QcAction::Retest.notes_required());
        assert!(QcAction::Reject.notes_required() && QcAction::Hold.notes_required());
    }

    #[test]
    fn transfer_destination_must_match_lot_status() {
        use BinType::*;
        let allowed = |s| {
            [Temporary, Preservation, Disposal, Returns]
                .into_iter()
                .filter(|b| transfer_bin_allowed(s, *b))
                .collect::<Vec<_>>()
        };
        assert_eq!(allowed(LotStatus::Quarantine), [Temporary]);
        assert_eq!(allowed(LotStatus::Released), [Preservation]);
        assert_eq!(allowed(LotStatus::Rejected), [Disposal, Returns]);
        assert_eq!(allowed(LotStatus::Retest), [Temporary, Preservation]);
    }
}
