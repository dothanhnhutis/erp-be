//! Đơn vị tính + hàng hoá + quy đổi theo từng hàng hoá.
//!
//! - Ghi đều trong transaction mở bằng `actor` (audit).
//! - Không đổi `dimension` / `ratio_to_anchor` của đơn vị và `base_uom_id` của hàng hoá sau khi
//!   tạo: mọi số lượng đã quy đổi theo chúng.
//! - Xoá thật, chỉ khi chưa được dùng (khoá ngoại RESTRICT); đã có lịch sử thì tắt `is_active`.

use rust_decimal::Decimal;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::item::{
        ConversionRecord, ConversionRejection, ItemDetail, ItemRecord, ItemStockLevels, ItemType,
        UomDimension, UomRecord,
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

/// Tên ràng buộc — application dịch sang thông báo tiếng Việt.
pub const UQ_UOMS_CODE: &str = "uq_uoms_code";
pub const UQ_ITEMS_CODE: &str = "uq_items_code";
pub const FK_ITEMS_BASE_UOM: &str = "fk_items_base_uom_id";
pub const FK_CONVERSIONS_ITEM: &str = "fk_item_uom_conversions_item_id";
pub const FK_CONVERSIONS_UOM: &str = "fk_item_uom_conversions_uom_id";
/// Trigger bảo vệ đơn vị hệ thống: không xoá, không đổi mã / nhóm / tỉ lệ.
pub const CHK_UOMS_SYSTEM_PROTECTED: &str = "chk_uoms_system_protected";
/// Hàng không quản lý tồn kho thì không theo lô và không kiểm nhập.
pub const CHK_ITEMS_UNTRACKED_NO_LOT_QC: &str = "chk_items_untracked_no_lot_qc";
/// Hàng không quản lý tồn kho thì không có tồn tối thiểu / lượng đặt / ngưỡng hạn dùng.
pub const CHK_ITEMS_UNTRACKED_NO_STOCK_LEVELS: &str = "chk_items_untracked_no_stock_levels";
/// Hàng không quản lý tồn kho không có hạn dùng (không sản xuất ra lô).
pub const CHK_ITEMS_UNTRACKED_NO_SHELF_LIFE: &str = "chk_items_untracked_no_shelf_life";

// ---------------------------------------------------------------- sắp xếp

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UomSort {
    Code,
    Name,
    Dimension,
    CreatedAt,
    UpdatedAt,
}

impl SortField for UomSort {
    fn default_order(self) -> SortOrder {
        match self {
            UomSort::Code | UomSort::Name | UomSort::Dimension => SortOrder::Asc,
            UomSort::CreatedAt | UomSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemSort {
    Code,
    Name,
    ItemType,
    /// Mã đơn vị chính.
    BaseUomCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for ItemSort {
    fn default_order(self) -> SortOrder {
        match self {
            ItemSort::Code | ItemSort::Name | ItemSort::ItemType | ItemSort::BaseUomCode => {
                SortOrder::Asc
            }
            ItemSort::CreatedAt | ItemSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

// ---------------------------------------------------------------- lọc

/// `q`: tìm trong mã và tên (chứa chuỗi, không phân biệt hoa thường), đã trim.
/// `sort`: theo độ ưu tiên; tầng application luôn điền ít nhất 1 khoá.
#[derive(Debug, Clone)]
pub struct UomFilter {
    pub q: Option<String>,
    pub dimension: Option<UomDimension>,
    pub is_system: Option<bool>,
    pub is_active: Option<bool>,
    pub sort: Vec<SortKey<UomSort>>,
}

/// `q`: tìm trong mã, tên và tên gọi khác (`alias`).
#[derive(Debug, Clone)]
pub struct ItemFilter {
    pub q: Option<String>,
    pub item_type: Option<ItemType>,
    pub base_uom_id: Option<Uuid>,
    pub is_lot_managed: Option<bool>,
    pub requires_qc: Option<bool>,
    pub is_stock_tracked: Option<bool>,
    pub is_active: Option<bool>,
    pub sort: Vec<SortKey<ItemSort>>,
}

// ---------------------------------------------------------------- ghi

/// Mã đã chuẩn hoá (trim, viết hoa), tên đã trim. `ratio_to_anchor` có ↔ nhóm khác PACK
/// (application đã kiểm tra).
#[derive(Debug, Clone)]
pub struct NewUom {
    pub code: String,
    pub name: String,
    pub dimension: UomDimension,
    pub ratio_to_anchor: Option<Decimal>,
}

/// `None` = giữ nguyên.
#[derive(Debug, Clone, Default)]
pub struct UomPatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UomDeletion {
    Deleted,
    NotFound,
    /// Đơn vị hệ thống.
    System,
    /// Đang được `n` hàng hoá dùng (làm đơn vị chính hoặc trong bảng quy đổi).
    InUse(u64),
    /// Bảng khác (tồn kho, chứng từ...) còn trỏ tới.
    Referenced,
}

#[derive(Debug, Clone)]
pub struct NewItem {
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    pub item_type: ItemType,
    pub base_uom_id: Uuid,
    pub is_lot_managed: bool,
    pub requires_qc: bool,
    /// `false` → `is_lot_managed` / `requires_qc` phải `false` (CHECK `chk_items_untracked_no_lot_qc`).
    pub is_stock_tracked: bool,
    /// Phải trống khi `is_stock_tracked = false` (CHECK `chk_items_untracked_no_stock_levels`).
    pub stock_levels: ItemStockLevels,
}

/// `None` = giữ nguyên. `alias: Some(None)` = xoá tên gọi khác. Không có `base_uom_id` và
/// `is_stock_tracked` (không đổi sau khi tạo).
#[derive(Debug, Clone, Default)]
pub struct ItemPatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub alias: Option<Option<String>>,
    pub item_type: Option<ItemType>,
    pub is_lot_managed: Option<bool>,
    pub requires_qc: Option<bool>,
    pub is_active: Option<bool>,
    /// `Some(None)` = bỏ đặt.
    pub min_stock_qty_base: Option<Option<Decimal>>,
    pub reorder_qty_base: Option<Option<Decimal>>,
    pub expiry_warning_days: Option<Option<i32>>,
    pub shelf_life_months: Option<Option<i32>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemCreate {
    Done(Box<ItemRecord>),
    /// Đơn vị chính không tồn tại.
    UomNotFound,
    /// Đơn vị chính đang tắt.
    UomInactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemDeletion {
    Deleted,
    NotFound,
    /// Bảng khác (tồn kho, chứng từ...) còn trỏ tới.
    Referenced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversionWrite {
    /// `created` = thêm mới (không phải sửa hệ số).
    Done {
        record: ConversionRecord,
        created: bool,
    },
    ItemNotFound,
    UomNotFound,
    /// Thêm mới với đơn vị đang tắt (sửa hệ số dòng đã có thì vẫn được).
    UomInactive,
    Rejected(ConversionRejection),
}

// ---------------------------------------------------------------- trait

pub trait UomRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &UomFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<UomRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<UomRecord>, RepoError>> + Send;

    /// Luôn `is_system = false`. Mã trùng → `UniqueViolation(UQ_UOMS_CODE)`.
    fn create(
        &self,
        uom: NewUom,
        actor: &str,
    ) -> impl Future<Output = Result<UomRecord, RepoError>> + Send;

    /// `None` nếu không tồn tại. Mã trùng → `UniqueViolation(UQ_UOMS_CODE)`; đổi mã đơn vị hệ
    /// thống → `CheckViolation(CHK_UOMS_SYSTEM_PROTECTED)`.
    fn update(
        &self,
        id: Uuid,
        patch: UomPatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<UomRecord>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<UomDeletion, RepoError>> + Send;
}

pub trait ItemRepo: Send + Sync {
    fn list(
        &self,
        filter: &ItemFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<ItemRecord>, RepoError>> + Send;

    /// Kèm danh sách đơn vị dùng được (xem [`ItemDetail::units`]).
    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<ItemDetail>, RepoError>> + Send;

    /// Khoá chia sẻ đơn vị chính (`FOR SHARE`) để không bị tắt / xoá xen giữa.
    /// Mã trùng → `UniqueViolation(UQ_ITEMS_CODE)`.
    fn create(
        &self,
        item: NewItem,
        actor: &str,
    ) -> impl Future<Output = Result<ItemCreate, RepoError>> + Send;

    /// `None` nếu không tồn tại. Mã trùng → `UniqueViolation(UQ_ITEMS_CODE)`.
    fn update(
        &self,
        id: Uuid,
        patch: ItemPatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<ItemRecord>, RepoError>> + Send;

    /// Xoá kèm các dòng quy đổi trong cùng transaction.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ItemDeletion, RepoError>> + Send;

    /// Thêm hoặc sửa hệ số. Luật nhóm đơn vị: [`crate::entities::item::check_conversion`].
    /// `factor_to_base` đã được application kiểm tra (> 0, vừa `NUMERIC(18, 6)`).
    fn put_conversion(
        &self,
        item_id: Uuid,
        uom_id: Uuid,
        factor_to_base: Decimal,
        actor: &str,
    ) -> impl Future<Output = Result<ConversionWrite, RepoError>> + Send;

    /// `false` nếu hàng hoá chưa khai báo quy đổi cho đơn vị này.
    fn delete_conversion(
        &self,
        item_id: Uuid,
        uom_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}
