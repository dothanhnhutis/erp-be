//! Phiếu xuất kho: nháp → ghi sổ (`ISSUE` / `RETURN_OUT` / `SCRAP`, lượng âm) → huỷ (đảo).
//!
//! - Mọi thao tác ghi khoá đầu phiếu `FOR UPDATE` trước. Chỉ phiếu nháp sửa được dòng.
//! - Thêm dòng = chọn (lô, vị trí) theo FEFO trong các lô được xuất theo loại phiếu, tại thời
//!   điểm xuất của phiếu; một dòng gửi lên có thể tách thành nhiều dòng. Hàng quản lý theo lô
//!   phải chỉ rõ lô. Thiếu tồn lúc thêm dòng → từ chối dòng (nháp không giữ hàng).
//! - Ghi sổ kiểm tra lại mọi dòng theo trạng thái lô / vị trí lúc đó: trạng thái QC, hạn dùng,
//!   loại vị trí, vị trí không đang kiểm kê, thời điểm xuất không trước lúc nhận lô, đủ tồn.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        production::ProductionOrderStatus,
        stock::{LotStatus, StockDocStatus, StockShortfall},
        stock_issue::{IssueType, PickedLot, StockIssueDetail, StockIssueRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

/// NCC nhận hàng trả không tồn tại.
pub const FK_STOCK_ISSUES_VENDOR: &str = "fk_stock_issues_vendor_id";
/// Lệnh sản xuất không tồn tại.
pub const FK_STOCK_ISSUES_PRODUCTION_ORDER: &str = "fk_stock_issues_production_order_id";
/// Xuất sản xuất phải gắn lệnh; loại khác không gắn.
pub const CHK_STOCK_ISSUES_PRODUCTION_ORDER: &str = "chk_stock_issues_production_order";
/// Trả NCC thiếu cả NCC lẫn bên nhận.
pub const CHK_STOCK_ISSUES_RETURN_VENDOR: &str = "chk_stock_issues_return_vendor";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockIssueSort {
    IssueNumber,
    IssuedAt,
    Status,
    CreatedAt,
    UpdatedAt,
}

impl SortField for StockIssueSort {
    fn default_order(self) -> SortOrder {
        match self {
            StockIssueSort::Status => SortOrder::Asc,
            StockIssueSort::IssueNumber
            | StockIssueSort::IssuedAt
            | StockIssueSort::CreatedAt
            | StockIssueSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

/// `q`: số phiếu, số lệnh sản xuất / số lô ra, bên nhận, lý do, ghi chú. Ngày theo giờ Việt Nam, cả
/// 2 đầu.
#[derive(Debug, Clone)]
pub struct StockIssueFilter {
    pub q: Option<String>,
    pub status: Option<StockDocStatus>,
    pub issue_type: Option<IssueType>,
    pub vendor_id: Option<Uuid>,
    pub production_order_id: Option<Uuid>,
    /// Chỉ phiếu có dòng của hàng / lô này.
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    /// Chỉ phiếu có dòng xuất từ kho này.
    pub location_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<StockIssueSort>>,
}

/// Dòng gửi lên (số đã được application kiểm giới hạn cột). `uom_id` vắng → đơn vị chính.
///
/// - `lot_id` + `storage_bin_id`: đúng (lô, vị trí) đó.
/// - Thiếu một trong hai: chọn theo FEFO trong các (lô, vị trí) khớp phần đã chỉ (và trong kho
///   `location_id` nếu có), tách nhiều dòng khi một chỗ không đủ.
#[derive(Debug, Clone)]
pub struct NewIssueLine {
    pub item_id: Uuid,
    pub lot_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    /// Chỉ lấy hàng trong kho này (không lưu trên dòng).
    pub location_id: Option<Uuid>,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    /// Xuất sản xuất: dòng định mức của lệnh. Vắng → tự gắn khi lệnh chỉ có một dòng định mức
    /// của hàng này.
    pub material_id: Option<Uuid>,
    pub notes: Option<String>,
}

/// Dòng được đánh `line_no` 1, 2, 3… theo thứ tự sau khi tách.
#[derive(Debug, Clone)]
pub struct NewStockIssue {
    pub issue_type: IssueType,
    /// Bắt buộc với xuất sản xuất (lệnh đã phát / đang sản xuất).
    pub production_order_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
    pub counterparty: Option<String>,
    /// `None` → lúc tạo phiếu.
    pub issued_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewIssueLine>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị. Không đổi được loại phiếu / lệnh SX.
#[derive(Debug, Clone, Default)]
pub struct StockIssuePatch {
    pub vendor_id: Option<Option<Uuid>>,
    pub counterparty: Option<Option<String>>,
    pub issued_at: Option<DateTime<Utc>>,
    pub reason: Option<Option<String>>,
    pub notes: Option<Option<String>>,
}

impl StockIssuePatch {
    pub fn is_empty(&self) -> bool {
        self.vendor_id.is_none()
            && self.counterparty.is_none()
            && self.issued_at.is_none()
            && self.reason.is_none()
            && self.notes.is_none()
    }
}

/// Không đổi được lô / vị trí của dòng (xoá rồi thêm lại). Đổi `uom_id` → lấy lại hệ số.
#[derive(Debug, Clone, Default)]
pub struct IssueLinePatch {
    pub uom_id: Option<Uuid>,
    pub qty: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl IssueLinePatch {
    pub fn is_empty(&self) -> bool {
        self.uom_id.is_none() && self.qty.is_none() && self.notes.is_none()
    }
}

/// Vì sao một dòng không ghi / ghi sổ được.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueLineRejection {
    ItemNotFound,
    LotNotFound,
    /// Lô không thuộc hàng của dòng.
    LotItemMismatch,
    BinNotFound,
    /// Hàng quản lý theo lô: phải chỉ rõ lô.
    LotRequired,
    /// Loại phiếu không xuất được lô ở trạng thái QC này.
    LotStatusNotAllowed(LotStatus),
    /// Lô đã hết hạn tại ngày xuất (xuất sản xuất / bán).
    LotExpired,
    /// Lô đã duyệt nhưng tới ngày kiểm lại tại ngày xuất (xuất sản xuất / bán).
    LotRetestDue,
    /// Xuất sản xuất / bán chỉ lấy hàng ở vị trí bảo quản.
    BinTypeNotAllowed,
    /// Vị trí đang nằm trong phiếu kiểm kê đang đếm.
    BinCounting,
    UomNotUsable,
    /// Hệ số về đơn vị chính có hơn 6 chữ số thập phân.
    FactorTooPrecise,
    /// Thêm dòng: các (lô, vị trí) được xuất không đủ (`available` theo đơn vị chính).
    NotEnoughStock {
        available: Decimal,
    },
    /// Phần tách từ một lô lẻ quá 3 chữ số thập phân ở cả đơn vị yêu cầu lẫn đơn vị chính.
    CannotSplit,
    /// Thời điểm xuất trước lúc nhận lô (chỉ kiểm lúc ghi sổ).
    BeforeLotReceived,
    /// Xuất sản xuất: lệnh có nhiều (hoặc không có) dòng định mức của hàng này → chỉ rõ dòng.
    MaterialRequired,
    /// Dòng định mức không thuộc lệnh của phiếu.
    MaterialNotFound,
    /// Dòng định mức là hàng khác.
    MaterialItemMismatch,
    /// Chỉ xuất sản xuất mới gắn dòng định mức.
    MaterialNotAllowed,
    /// Ghi sổ xuất cho lệnh pha chế: dòng chưa có người xác nhận cân.
    NotVerified,
    /// Ghi sổ xuất cho lệnh pha chế / xác nhận cân: dòng chưa nhập số cân thực tế.
    NotWeighed,
    /// Người xác nhận cân phải khác người cân.
    VerifierIsWeigher,
    /// Chỉ phiếu xuất sản xuất mới nhập số cân.
    WeighNotAllowed,
}

/// Kết quả thao tác ghi trên phiếu xuất kho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    /// Trạng thái hiện tại không cho thao tác này.
    WrongStatus(StockDocStatus),
    /// `(line_no, lý do)`. Khi tạo phiếu, `line_no` = thứ tự dòng trong request (từ 1); thêm
    /// dòng = số dòng sẽ cấp.
    LinesRejected(Vec<(i32, IssueLineRejection)>),
    /// Ghi sổ phiếu chưa có dòng nào.
    NoLines,
    /// Ghi sổ: vị trí không đủ tồn (gộp mọi dòng cùng lô + vị trí).
    Shortfall(Vec<StockShortfall>),
    /// Huỷ: các vị trí (`kho/khu/vị trí`) đang kiểm kê.
    BinsCounting(Vec<String>),
    /// Lệnh sản xuất của phiếu không tồn tại.
    OrderNotFound,
    /// Lệnh sản xuất không còn nhận xuất / huỷ xuất (chưa phát, đã hoàn thành / huỷ).
    OrderNotOpen(ProductionOrderStatus),
}

/// Gợi ý cho một dòng: các (lô, vị trí) theo FEFO và phần còn thiếu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickOutcome {
    pub item: ItemRef,
    /// Lượng cần (đơn vị chính).
    pub requested_qty_base: Decimal,
    pub picks: Vec<PickedLot>,
    /// 0 = đủ.
    pub short_qty_base: Decimal,
}

pub trait StockIssueRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &StockIssueFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<StockIssueRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<StockIssueDetail>, RepoError>> + Send;

    /// Lấy số phiếu (`GI{YYMM}-{seq}`) trong cùng transaction. Mọi dòng hợp lệ, không thì
    /// rollback cả phiếu và báo mọi dòng sai một lần.
    fn create(
        &self,
        issue: NewStockIssue,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp.
    fn update(
        &self,
        id: Uuid,
        patch: StockIssuePatch,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp; xoá kèm các dòng.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<()>, RepoError>> + Send;

    /// Chỉ phiếu nháp: thêm nhiều dòng một lần (một transaction; một dòng sai → không thêm gì).
    fn add_lines(
        &self,
        issue_id: Uuid,
        lines: Vec<NewIssueLine>,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp. Có thể thêm nhiều dòng (tách theo FEFO).
    fn add_line(
        &self,
        issue_id: Uuid,
        line: NewIssueLine,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        patch: IssueLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<()>, RepoError>> + Send;

    /// DRAFT → POSTED: kiểm tra lại mọi dòng, đủ tồn, ghi bút toán âm tại `issued_at`.
    ///
    /// Xuất sản xuất: lệnh phải đang mở; lệnh pha chế đòi mọi dòng đã kiểm cân; trừ phần lệnh
    /// đang giữ ở (lô, vị trí) của dòng trước khi ghi bút toán; lệnh đã phát → đang sản xuất.
    fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    /// POSTED → CANCELLED: đảo mọi bút toán của phiếu (hàng về lại đúng lô + vị trí).
    /// Xuất sản xuất: chỉ khi lệnh còn mở (phần đã giữ không giữ lại).
    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    /// Người cân nhập số cân thực tế (theo đơn vị của dòng) cho dòng phiếu xuất sản xuất nháp:
    /// thay `qty` (số ghi sổ), giữ `planned_qty`, xoá xác nhận cũ. Cân dư phải còn đủ tồn chưa
    /// ai giữ (cộng phần lệnh đang giữ) tại (lô, vị trí) của dòng.
    fn weigh_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        qty: Decimal,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    /// Ghi người xác nhận cân cho dòng đã cân (phiếu nháp); phải khác người cân.
    fn verify_line(
        &self,
        issue_id: Uuid,
        line_id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<IssueWrite<StockIssueDetail>, RepoError>> + Send;

    /// Gợi ý (lô, vị trí) cho từng dòng như lúc thêm dòng, không ghi gì. Thiếu tồn không phải
    /// lỗi: trả phần lấy được + phần thiếu. Có lệnh SX → tính cả phần lệnh đang giữ, ưu tiên lô
    /// đã giữ.
    fn suggest(
        &self,
        issue_type: IssueType,
        production_order_id: Option<Uuid>,
        at: DateTime<Utc>,
        lines: &[NewIssueLine],
    ) -> impl Future<Output = Result<Vec<Result<PickOutcome, IssueLineRejection>>, RepoError>> + Send;
}
