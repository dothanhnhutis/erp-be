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

pub const UQ_UOMS_CODE: &str = "uq_uoms_code";
pub const UQ_ITEMS_CODE: &str = "uq_items_code";
pub const FK_ITEMS_BASE_UOM: &str = "fk_items_base_uom_id";
pub const FK_CONVERSIONS_ITEM: &str = "fk_item_uom_conversions_item_id";
pub const FK_CONVERSIONS_UOM: &str = "fk_item_uom_conversions_uom_id";
pub const CHK_UOMS_SYSTEM_PROTECTED: &str = "chk_uoms_system_protected";
pub const CHK_ITEMS_UNTRACKED_NO_LOT_QC: &str = "chk_items_untracked_no_lot_qc";
pub const CHK_ITEMS_UNTRACKED_NO_STOCK_LEVELS: &str = "chk_items_untracked_no_stock_levels";
pub const CHK_ITEMS_UNTRACKED_NO_SHELF_LIFE: &str = "chk_items_untracked_no_shelf_life";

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

#[derive(Debug, Clone)]
pub struct UomFilter {
    pub q: Option<String>,
    pub dimension: Option<UomDimension>,
    pub is_system: Option<bool>,
    pub is_active: Option<bool>,
    pub sort: Vec<SortKey<UomSort>>,
}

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

#[derive(Debug, Clone)]
pub struct NewUom {
    pub code: String,
    pub name: String,
    pub dimension: UomDimension,
    pub ratio_to_anchor: Option<Decimal>,
}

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
    System,
    InUse(u64),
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
    pub is_stock_tracked: bool,
    pub stock_levels: ItemStockLevels,
}

#[derive(Debug, Clone, Default)]
pub struct ItemPatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub alias: Option<Option<String>>,
    pub item_type: Option<ItemType>,
    pub is_lot_managed: Option<bool>,
    pub requires_qc: Option<bool>,
    pub is_active: Option<bool>,
    pub min_stock_qty_base: Option<Option<Decimal>>,
    pub reorder_qty_base: Option<Option<Decimal>>,
    pub expiry_warning_days: Option<Option<i32>>,
    pub shelf_life_months: Option<Option<i32>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemCreate {
    Done(Box<ItemRecord>),
    UomNotFound,
    UomInactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemDeletion {
    Deleted,
    NotFound,
    Referenced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversionWrite {
    Done {
        record: ConversionRecord,
        created: bool,
    },
    ItemNotFound,
    UomNotFound,
    UomInactive,
    Rejected(ConversionRejection),
}

pub trait UomRepo: Send + Sync {
    fn list(
        &self,
        filter: &UomFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<UomRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<UomRecord>, RepoError>> + Send;

    fn create(
        &self,
        uom: NewUom,
        actor: &str,
    ) -> impl Future<Output = Result<UomRecord, RepoError>> + Send;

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

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<ItemDetail>, RepoError>> + Send;

    fn create(
        &self,
        item: NewItem,
        actor: &str,
    ) -> impl Future<Output = Result<ItemCreate, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: ItemPatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<ItemRecord>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<ItemDeletion, RepoError>> + Send;

    fn put_conversion(
        &self,
        item_id: Uuid,
        uom_id: Uuid,
        factor_to_base: Decimal,
        actor: &str,
    ) -> impl Future<Output = Result<ConversionWrite, RepoError>> + Send;

    fn delete_conversion(
        &self,
        item_id: Uuid,
        uom_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<bool, RepoError>> + Send;
}
