//! Nhà cung cấp + phiếu mua hàng.
//!
//! - Ghi đều trong transaction mở bằng `actor` (audit).
//! - Nhà cung cấp: xoá thật chỉ khi chưa có phiếu mua hàng; đã có thì tắt `is_active`.
//! - Phiếu: mọi thao tác ghi khoá phần đầu phiếu `FOR UPDATE` trước, nên kiểm tra trạng thái và
//!   đánh `line_no` không chạy chồng nhau. Chỉ phiếu nháp sửa được dòng.
//! - Dòng: hàng phải đang bật và nằm trong danh sách hàng của nhà cung cấp; đơn vị phải là một
//!   đơn vị dùng được của hàng hoá. Hệ số về đơn vị chính do repo lấy và lưu vào dòng.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        purchase_order::{Currency, PoStatus, PurchaseOrderDetail, PurchaseOrderRecord},
        vendor::{VendorItemRecord, VendorRecord},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

/// Tên ràng buộc — application dịch sang thông báo tiếng Việt.
pub const UQ_VENDORS_CODE: &str = "uq_vendors_code";
/// Mã hàng của NCC trùng trong cùng một NCC.
pub const UQ_VENDOR_ITEMS_VENDOR_ITEM_CODE: &str = "uq_vendor_items_vendor_item_code";
pub const FK_VENDOR_ITEMS_VENDOR: &str = "fk_vendor_items_vendor_id";
pub const FK_VENDOR_ITEMS_ITEM: &str = "fk_vendor_items_item_id";
pub const UQ_PURCHASE_ORDERS_PO_NUMBER: &str = "uq_purchase_orders_po_number";
pub const FK_PURCHASE_ORDERS_VENDOR: &str = "fk_purchase_orders_vendor_id";
pub const FK_PURCHASE_ORDER_LINES_ITEM: &str = "fk_purchase_order_lines_item_id";
pub const FK_PURCHASE_ORDER_LINES_UOM: &str = "fk_purchase_order_lines_uom_id";
/// Tiền VND phải có tỉ giá 1.
pub const CHK_PURCHASE_ORDERS_VND_RATE: &str = "chk_purchase_orders_vnd_rate";
/// Ngày giao dự kiến không được trước ngày đặt hàng.
pub const CHK_PURCHASE_ORDERS_EXPECTED_DELIVERY_DATE: &str =
    "chk_purchase_orders_expected_delivery_date";

// ---------------------------------------------------------------- sắp xếp

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorSort {
    Code,
    Name,
    CreatedAt,
    UpdatedAt,
}

impl SortField for VendorSort {
    fn default_order(self) -> SortOrder {
        match self {
            VendorSort::Code | VendorSort::Name => SortOrder::Asc,
            VendorSort::CreatedAt | VendorSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PurchaseOrderSort {
    PoNumber,
    OrderDate,
    /// Phiếu chưa có ngày giao luôn ở cuối.
    ExpectedDeliveryDate,
    Status,
    /// Mã nhà cung cấp.
    VendorCode,
    TotalAmountVnd,
    CreatedAt,
    UpdatedAt,
}

impl SortField for PurchaseOrderSort {
    fn default_order(self) -> SortOrder {
        match self {
            PurchaseOrderSort::Status | PurchaseOrderSort::VendorCode => SortOrder::Asc,
            PurchaseOrderSort::PoNumber
            | PurchaseOrderSort::OrderDate
            | PurchaseOrderSort::ExpectedDeliveryDate
            | PurchaseOrderSort::TotalAmountVnd
            | PurchaseOrderSort::CreatedAt
            | PurchaseOrderSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

// ---------------------------------------------------------------- lọc

/// `q`: tìm trong mã, tên, tên gọi khác, MST, số điện thoại, email (đã trim).
/// `sort`: theo độ ưu tiên; tầng application luôn điền ít nhất 1 khoá.
#[derive(Debug, Clone)]
pub struct VendorFilter {
    pub q: Option<String>,
    pub is_active: Option<bool>,
    /// Chỉ nhà cung cấp có hàng này trong danh sách.
    pub item_id: Option<Uuid>,
    pub sort: Vec<SortKey<VendorSort>>,
}

/// Danh sách hàng của một nhà cung cấp, sắp theo mã hàng.
#[derive(Debug, Clone, Default)]
pub struct VendorItemFilter {
    /// Tìm trong mã, tên, tên gọi khác của hàng.
    pub q: Option<String>,
    /// Trạng thái của hàng hoá.
    pub is_active: Option<bool>,
}

/// `q`: tìm trong số phiếu, mã và tên nhà cung cấp.
#[derive(Debug, Clone)]
pub struct PurchaseOrderFilter {
    pub q: Option<String>,
    pub vendor_id: Option<Uuid>,
    pub status: Option<PoStatus>,
    /// Chỉ phiếu có dòng đặt hàng này.
    pub item_id: Option<Uuid>,
    /// `order_date` trong khoảng, tính cả 2 đầu.
    pub order_date_from: Option<NaiveDate>,
    pub order_date_to: Option<NaiveDate>,
    pub sort: Vec<SortKey<PurchaseOrderSort>>,
}

// ---------------------------------------------------------------- ghi: nhà cung cấp

/// Mã đã chuẩn hoá (trim, viết hoa); văn bản đã trim, rỗng → `None`; email chữ thường.
#[derive(Debug, Clone, Default)]
pub struct NewVendor {
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    pub tax_code: Option<String>,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub notes: Option<String>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị của trường tuỳ chọn.
#[derive(Debug, Clone, Default)]
pub struct VendorPatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub alias: Option<Option<String>>,
    pub tax_code: Option<Option<String>>,
    pub address: Option<Option<String>>,
    pub phone: Option<Option<String>>,
    pub email: Option<Option<String>>,
    pub notes: Option<Option<String>>,
    pub is_active: Option<bool>,
}

impl VendorPatch {
    pub fn is_empty(&self) -> bool {
        self.code.is_none()
            && self.name.is_none()
            && self.alias.is_none()
            && self.tax_code.is_none()
            && self.address.is_none()
            && self.phone.is_none()
            && self.email.is_none()
            && self.notes.is_none()
            && self.is_active.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VendorDeletion {
    Deleted,
    NotFound,
    /// Đã có `n` phiếu mua hàng (mọi trạng thái).
    InUse(u64),
    /// Là nguồn của `n` tài liệu hàng hoá (lịch sử MSDS / TDS... phải giữ).
    HasDocuments(u64),
    /// Bảng khác còn trỏ tới.
    Referenced,
}

/// Mã / tên hàng theo cách gọi của NCC (đã chuẩn hoá: trim, rỗng → `None`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VendorItemNames {
    pub vendor_item_code: Option<String>,
    pub vendor_item_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorItemWrite {
    /// `created` = vừa thêm (không phải đã có sẵn).
    Done {
        record: VendorItemRecord,
        created: bool,
    },
    VendorNotFound,
    ItemNotFound,
    /// Thêm mới hàng đang tắt (hàng đã có trong danh sách thì vẫn trả `Done`).
    ItemInactive,
    /// Hàng không quản lý tồn kho (vd nước RO tự sản xuất): không mua nên không vào danh sách.
    ItemNotStockTracked,
}

// ---------------------------------------------------------------- ghi: phiếu mua hàng

/// Dòng gửi lên. Số đã được application kiểm tra giới hạn (`NUMERIC` của cột).
#[derive(Debug, Clone)]
pub struct NewPoLine {
    pub item_id: Uuid,
    pub uom_id: Uuid,
    pub ordered_qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
    pub notes: Option<String>,
}

/// `created_by` = user tạo phiếu. `exchange_rate` đã chuẩn hoá theo `currency` (VND → 1).
/// `order_date: None` → hôm nay theo giờ Việt Nam. Dòng được đánh `line_no` 1, 2, 3… theo thứ tự.
#[derive(Debug, Clone)]
pub struct NewPurchaseOrder {
    pub vendor_id: Uuid,
    pub order_date: Option<NaiveDate>,
    pub expected_delivery_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub shipping_fee: Decimal,
    pub discount_amount: Decimal,
    pub notes: Option<String>,
    pub created_by: Uuid,
    pub lines: Vec<NewPoLine>,
}

/// `None` = giữ nguyên; `Some(None)` = xoá giá trị. Chỉ `expected_delivery_date` và `notes` sửa
/// được khi phiếu đã xác nhận (xem [`PurchaseOrderPatch::touches_draft_only_fields`]).
///
/// Đổi `currency` sang VND mà không gửi `exchange_rate` → tỉ giá về 1; VND kèm tỉ giá khác 1 →
/// `CheckViolation(CHK_PURCHASE_ORDERS_VND_RATE)`.
#[derive(Debug, Clone, Default)]
pub struct PurchaseOrderPatch {
    pub vendor_id: Option<Uuid>,
    pub order_date: Option<NaiveDate>,
    pub expected_delivery_date: Option<Option<NaiveDate>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub shipping_fee: Option<Decimal>,
    pub discount_amount: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl PurchaseOrderPatch {
    /// Có trường chỉ sửa được khi phiếu còn nháp.
    pub fn touches_draft_only_fields(&self) -> bool {
        self.vendor_id.is_some()
            || self.order_date.is_some()
            || self.currency.is_some()
            || self.exchange_rate.is_some()
            || self.shipping_fee.is_some()
            || self.discount_amount.is_some()
    }

    pub fn is_empty(&self) -> bool {
        !self.touches_draft_only_fields()
            && self.expected_delivery_date.is_none()
            && self.notes.is_none()
    }
}

/// Không đổi được hàng của dòng (xoá dòng rồi thêm lại). Đổi `uom_id` → lấy lại hệ số.
#[derive(Debug, Clone, Default)]
pub struct PoLinePatch {
    pub uom_id: Option<Uuid>,
    pub ordered_qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    pub notes: Option<Option<String>>,
}

impl PoLinePatch {
    pub fn is_empty(&self) -> bool {
        self.uom_id.is_none()
            && self.ordered_qty.is_none()
            && self.unit_price.is_none()
            && self.vat_rate_pct.is_none()
            && self.notes.is_none()
    }
}

/// Vì sao một dòng không ghi / xác nhận được.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineRejection {
    ItemNotFound,
    ItemInactive,
    /// Hàng không có trong danh sách hàng của nhà cung cấp trên phiếu.
    ItemNotSupplied,
    /// Không phải đơn vị dùng được của hàng hoá: đơn vị chính, đơn vị chuẩn cùng nhóm đang bật,
    /// hoặc đơn vị có dòng quy đổi (đơn vị đang bật).
    UomNotUsable,
    /// Hệ số về đơn vị chính có hơn 6 chữ số thập phân: đơn vị quá nhỏ so với đơn vị chính.
    FactorTooPrecise,
}

/// Kết quả thao tác ghi trên phiếu mua hàng.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoWrite<T> {
    Done(T),
    NotFound,
    LineNotFound,
    /// Trạng thái hiện tại không cho thao tác này.
    WrongStatus(PoStatus),
    VendorNotFound,
    VendorInactive,
    /// `(line_no, lý do)`. Khi tạo phiếu, `line_no` = thứ tự dòng trong request (từ 1).
    LinesRejected(Vec<(i32, LineRejection)>),
    /// Xác nhận phiếu chưa có dòng nào.
    NoLines,
    /// Xác nhận phiếu có tổng tiền âm (chiết khấu lớn hơn tổng các khoản).
    NegativeTotal,
    /// Huỷ phiếu đã nhận hàng (có dòng `received_qty > 0`).
    HasReceipts,
}

// ---------------------------------------------------------------- trait

pub trait VendorRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &VendorFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<VendorRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<VendorRecord>, RepoError>> + Send;

    /// Mã trùng → `UniqueViolation(UQ_VENDORS_CODE)`.
    fn create(
        &self,
        vendor: NewVendor,
        actor: &str,
    ) -> impl Future<Output = Result<VendorRecord, RepoError>> + Send;

    /// `None` nếu không tồn tại. Mã trùng → `UniqueViolation(UQ_VENDORS_CODE)`.
    fn update(
        &self,
        id: Uuid,
        patch: VendorPatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<VendorRecord>, RepoError>> + Send;

    /// Xoá kèm danh sách hàng trong cùng transaction.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<VendorDeletion, RepoError>> + Send;

    /// `None` nếu nhà cung cấp không tồn tại. Sắp theo mã hàng.
    fn list_items(
        &self,
        vendor_id: Uuid,
        filter: &VendorItemFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Option<Paged<VendorItemRecord>>, RepoError>> + Send;

    /// Thêm hàng vào danh sách, hoặc thay mã / tên của NCC nếu đã có
    /// (`Done { created: false }`). Mã trùng trong NCC →
    /// `UniqueViolation(UQ_VENDOR_ITEMS_VENDOR_ITEM_CODE)`.
    fn put_item(
        &self,
        vendor_id: Uuid,
        item_id: Uuid,
        names: &VendorItemNames,
        actor: &str,
    ) -> impl Future<Output = Result<VendorItemWrite, RepoError>> + Send;

    /// `false` nếu hàng không có trong danh sách.
    fn delete_item(
        &self,
        vendor_id: Uuid,
        item_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}

pub trait PurchaseOrderRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &PurchaseOrderFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<PurchaseOrderRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<PurchaseOrderDetail>, RepoError>> + Send;

    /// Lấy số phiếu (`PO{YYMM}-{seq}`) trong cùng transaction: lỗi thì không mất số.
    /// Nhà cung cấp phải đang bật; mọi dòng hợp lệ, không thì rollback cả phiếu.
    fn create(
        &self,
        order: NewPurchaseOrder,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    /// Nháp: sửa được mọi trường. Đã xác nhận / nhận một phần: chỉ ngày giao và ghi chú.
    /// Đổi nhà cung cấp: không kiểm tra lại dòng ở đây (xác nhận sẽ kiểm tra).
    fn update(
        &self,
        id: Uuid,
        patch: PurchaseOrderPatch,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    /// Chỉ phiếu nháp; xoá kèm các dòng.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<()>, RepoError>> + Send;

    /// Chỉ phiếu nháp. `line_no` = lớn nhất hiện có + 1.
    fn add_line(
        &self,
        po_id: Uuid,
        line: NewPoLine,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn update_line(
        &self,
        po_id: Uuid,
        line_id: Uuid,
        patch: PoLinePatch,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    fn delete_line(
        &self,
        po_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<()>, RepoError>> + Send;

    /// DRAFT → CONFIRMED. Kiểm tra lại: có dòng, nhà cung cấp đang bật, mọi hàng đang bật và còn
    /// trong danh sách của nhà cung cấp, tổng tiền không âm.
    fn confirm(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;

    /// DRAFT / CONFIRMED (chưa nhận dòng nào) → CANCELLED.
    fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> impl Future<Output = Result<PoWrite<PurchaseOrderDetail>, RepoError>> + Send;
}
