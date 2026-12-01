//! Công thức (BOM): nháp → gửi duyệt → duyệt (ACTIVE) → ngưng (OBSOLETE).
//!
//! - Chỉ nháp sửa / xoá được; nội dung (pha + dòng) thay cả khối một lần để kiểm luật pha
//!   trọn vẹn. Gửi duyệt rồi vẫn sửa được (người duyệt thấy bản mới nhất).
//! - Duyệt: người duyệt khác người lập. Hiệu lực [from, to): BOM ACTIVE cũ của cùng hàng bắt đầu
//!   TRƯỚC ngày hiệu lực của bản mới được tự đặt `to` = ngày đó; bản ACTIVE bắt đầu từ ngày đó
//!   trở đi → từ chối (phải ngưng trước).
//! - Thành phần không được dẫn ngược về hàng ra ở cấp nào (DB chặn vòng).

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::production::{BomDetail, BomProblem, BomRecord, BomStatus, ProductionType},
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

/// Thành phần dẫn ngược về hàng ra (vòng công thức).
pub const CHK_BOM_LINES_NO_CYCLE: &str = "chk_bom_lines_no_cycle";
/// Hai BOM ACTIVE của cùng hàng chồng khoảng hiệu lực.
pub const EX_BOMS_ACTIVE_PERIOD: &str = "ex_boms_active_period";
/// Người duyệt trùng người lập.
pub const CHK_BOMS_APPROVER: &str = "chk_boms_approver";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BomSort {
    ItemCode,
    Version,
    Status,
    EffectiveFrom,
    CreatedAt,
    UpdatedAt,
}

impl SortField for BomSort {
    fn default_order(self) -> SortOrder {
        match self {
            BomSort::ItemCode | BomSort::Status => SortOrder::Asc,
            BomSort::Version | BomSort::EffectiveFrom | BomSort::CreatedAt | BomSort::UpdatedAt => {
                SortOrder::Desc
            }
        }
    }
}

/// `q`: mã / tên hàng ra, ghi chú.
#[derive(Debug, Clone)]
pub struct BomFilter {
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    /// Có dòng dùng hàng này làm thành phần.
    pub component_item_id: Option<Uuid>,
    pub production_type: Option<ProductionType>,
    pub status: Option<BomStatus>,
    /// Chỉ nháp đã gửi duyệt (`true`) / chưa gửi (`false`).
    pub submitted: Option<bool>,
    /// ACTIVE và có hiệu lực tại ngày này.
    pub effective_on: Option<NaiveDate>,
    pub sort: Vec<SortKey<BomSort>>,
}

/// Pha (pha chế): mã A, B, C… duy nhất trong công thức; thứ tự = thứ tự trong danh sách.
#[derive(Debug, Clone)]
pub struct NewBomPhase {
    pub code: String,
    pub name: String,
    pub instructions: Option<String>,
}

/// `uom_id` vắng → đơn vị chính của thành phần.
#[derive(Debug, Clone)]
pub struct NewBomLine {
    /// Mã pha (bắt buộc với pha chế).
    pub phase_code: Option<String>,
    pub component_item_id: Uuid,
    pub uom_id: Option<Uuid>,
    pub qty: Decimal,
    pub scrap_rate: Decimal,
    pub notes: Option<String>,
}

/// Toàn bộ pha + dòng (dòng đánh số 1, 2, 3… theo thứ tự).
#[derive(Debug, Clone)]
pub struct BomContent {
    pub phases: Vec<NewBomPhase>,
    pub lines: Vec<NewBomLine>,
}

/// Version = version lớn nhất của hàng + 1. `uom_id` vắng → đơn vị chính của hàng ra.
#[derive(Debug, Clone)]
pub struct NewBom {
    pub item_id: Uuid,
    pub production_type: ProductionType,
    pub output_qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub yield_rate: Decimal,
    pub effective_from: NaiveDate,
    pub effective_to: Option<NaiveDate>,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub content: BomContent,
}

/// `None` = giữ nguyên. Không đổi hàng ra / loại sản xuất (tạo công thức khác).
#[derive(Debug, Clone, Default)]
pub struct BomPatch {
    pub output_qty: Option<Decimal>,
    pub uom_id: Option<Uuid>,
    pub yield_rate: Option<Decimal>,
    pub effective_from: Option<NaiveDate>,
    pub effective_to: Option<Option<NaiveDate>>,
    pub notes: Option<Option<String>>,
}

impl BomPatch {
    pub fn is_empty(&self) -> bool {
        self.output_qty.is_none()
            && self.uom_id.is_none()
            && self.yield_rate.is_none()
            && self.effective_from.is_none()
            && self.effective_to.is_none()
            && self.notes.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BomWrite<T> {
    Done(T),
    NotFound,
    WrongStatus(BomStatus),
    Rejected(Vec<BomProblem>),
    /// Duyệt: nháp chưa gửi duyệt. Gửi duyệt: đã gửi rồi.
    NotSubmitted,
    AlreadySubmitted,
    /// Người duyệt là người lập.
    SelfApproval,
    /// Duyệt: các version ACTIVE bắt đầu từ ngày hiệu lực của bản này trở đi.
    Overlap(Vec<BomRecord>),
    /// Thành phần dẫn ngược về hàng ra.
    Cycle,
    /// Hiệu lực `to` ≤ `from`.
    InvalidPeriod,
}

pub trait BomRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &BomFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<BomRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<BomDetail>, RepoError>> + Send;

    fn create(
        &self,
        bom: NewBom,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    /// Chỉ nháp.
    fn update(
        &self,
        id: Uuid,
        patch: BomPatch,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    /// Chỉ nháp: thay toàn bộ pha + dòng.
    fn replace_content(
        &self,
        id: Uuid,
        content: BomContent,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    /// Chỉ nháp; xoá kèm pha + dòng.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<()>, RepoError>> + Send;

    /// Nháp → đã gửi duyệt.
    fn submit(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    /// Nháp đã gửi → ACTIVE (người duyệt khác người lập), cắt hiệu lực bản ACTIVE trước.
    fn approve(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    /// Nháp đã gửi → nháp chưa gửi, ghi lý do.
    fn reject(
        &self,
        id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    /// ACTIVE → OBSOLETE.
    fn obsolete(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;

    /// Chép nội dung sang version mới (nháp) của cùng hàng, hiệu lực từ `effective_from`.
    fn copy(
        &self,
        id: Uuid,
        effective_from: NaiveDate,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<BomWrite<BomDetail>, RepoError>> + Send;
}
