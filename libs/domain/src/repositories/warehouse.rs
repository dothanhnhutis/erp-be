//! Kho 3 cấp: kho → khu vực → vị trí.
//!
//! - Ghi đều trong transaction mở bằng `actor` (audit).
//! - Không chuyển cấp cha: patch không có `location_id` / `zone_id`.
//! - Tạo con / bật lại con: mọi cấp trên phải đang bật; repo khoá dòng cha (`FOR SHARE`) nên
//!   không ai tắt cha xen giữa lúc kiểm tra và lúc ghi.
//! - Xoá thật, chỉ khi chưa có con và chưa bị bảng khác tham chiếu (khoá ngoại RESTRICT).

use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::warehouse::{BinRecord, BinType, LocationRecord, ZoneRecord, ZoneType},
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

/// Tên ràng buộc — application dịch sang thông báo tiếng Việt.
pub const UQ_LOCATIONS_CODE: &str = "uq_locations_code";
pub const UQ_ZONES_LOCATION_CODE: &str = "uq_warehouse_zones_location_id_code";
pub const UQ_BINS_ZONE_CODE: &str = "uq_storage_bins_zone_id_code";
pub const FK_ZONES_LOCATION: &str = "fk_warehouse_zones_location_id";
pub const FK_BINS_ZONE: &str = "fk_storage_bins_zone_id";

// ---------------------------------------------------------------- sắp xếp

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationSort {
    Code,
    Name,
    CreatedAt,
    UpdatedAt,
    ZoneCount,
}

impl SortField for LocationSort {
    fn default_order(self) -> SortOrder {
        match self {
            LocationSort::Code | LocationSort::Name => SortOrder::Asc,
            LocationSort::CreatedAt | LocationSort::UpdatedAt | LocationSort::ZoneCount => {
                SortOrder::Desc
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneSort {
    Code,
    Name,
    ZoneType,
    /// Mã kho chứa khu vực.
    LocationCode,
    CreatedAt,
    UpdatedAt,
    BinCount,
}

impl SortField for ZoneSort {
    fn default_order(self) -> SortOrder {
        match self {
            ZoneSort::Code | ZoneSort::Name | ZoneSort::ZoneType | ZoneSort::LocationCode => {
                SortOrder::Asc
            }
            ZoneSort::CreatedAt | ZoneSort::UpdatedAt | ZoneSort::BinCount => SortOrder::Desc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinSort {
    Code,
    Name,
    BinType,
    ZoneCode,
    LocationCode,
    CreatedAt,
    UpdatedAt,
}

impl SortField for BinSort {
    fn default_order(self) -> SortOrder {
        match self {
            BinSort::Code
            | BinSort::Name
            | BinSort::BinType
            | BinSort::ZoneCode
            | BinSort::LocationCode => SortOrder::Asc,
            BinSort::CreatedAt | BinSort::UpdatedAt => SortOrder::Desc,
        }
    }
}

// ---------------------------------------------------------------- lọc

/// `q`: tìm trong mã và tên (chứa chuỗi, không phân biệt hoa thường), đã trim.
/// `usable`: lọc theo "dùng được" (chính nó và mọi cấp trên đều bật).
/// `sort`: theo độ ưu tiên; tầng application luôn điền ít nhất 1 khoá.
#[derive(Debug, Clone)]
pub struct LocationFilter {
    pub q: Option<String>,
    pub is_active: Option<bool>,
    pub usable: Option<bool>,
    pub sort: Vec<SortKey<LocationSort>>,
}

#[derive(Debug, Clone)]
pub struct ZoneFilter {
    pub q: Option<String>,
    pub location_id: Option<Uuid>,
    pub zone_type: Option<ZoneType>,
    pub is_active: Option<bool>,
    pub usable: Option<bool>,
    pub sort: Vec<SortKey<ZoneSort>>,
}

#[derive(Debug, Clone)]
pub struct BinFilter {
    pub q: Option<String>,
    pub location_id: Option<Uuid>,
    pub zone_id: Option<Uuid>,
    pub bin_type: Option<BinType>,
    pub is_active: Option<bool>,
    pub usable: Option<bool>,
    pub sort: Vec<SortKey<BinSort>>,
}

// ---------------------------------------------------------------- ghi

/// Mã đã chuẩn hoá (trim, viết hoa), tên đã trim.
#[derive(Debug, Clone)]
pub struct NewLocation {
    pub code: String,
    pub name: String,
    pub address: Option<String>,
}

/// `None` = giữ nguyên. `address: Some(None)` = xoá địa chỉ.
#[derive(Debug, Clone, Default)]
pub struct LocationPatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub address: Option<Option<String>>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct NewZone {
    pub location_id: Uuid,
    pub code: String,
    pub name: String,
    pub zone_type: ZoneType,
}

#[derive(Debug, Clone, Default)]
pub struct ZonePatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub zone_type: Option<ZoneType>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct NewBin {
    pub zone_id: Uuid,
    pub code: String,
    pub name: String,
    pub bin_type: BinType,
}

#[derive(Debug, Clone, Default)]
pub struct BinPatch {
    pub code: Option<String>,
    pub name: Option<String>,
    pub bin_type: Option<BinType>,
    pub is_active: Option<bool>,
}

/// Kết quả ghi một bản ghi có cấp cha (khu vực, vị trí).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildWrite<T> {
    Done(T),
    /// Bản ghi cần sửa không tồn tại.
    NotFound,
    /// Cấp cha không tồn tại (khi tạo).
    ParentNotFound,
    /// Có cấp trên đang tắt: không tạo được con, không bật lại được con.
    ParentInactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarehouseDeletion {
    Deleted,
    NotFound,
    /// Còn `n` bản ghi cấp con (khu vực của kho / vị trí của khu vực).
    HasChildren(u64),
    /// Bảng khác (tồn kho, chứng từ...) còn trỏ tới → chỉ tắt được, không xoá được.
    Referenced,
}

// ---------------------------------------------------------------- trait

pub trait LocationRepo: Send + Sync {
    /// Thứ tự: các khoá `sort`, rồi `id` cùng chiều khoá đầu.
    fn list(
        &self,
        filter: &LocationFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<LocationRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<LocationRecord>, RepoError>> + Send;

    /// Mã trùng → `UniqueViolation(UQ_LOCATIONS_CODE)`.
    fn create(
        &self,
        location: NewLocation,
        actor: &str,
    ) -> impl Future<Output = Result<LocationRecord, RepoError>> + Send;

    /// `None` nếu không tồn tại. Mã trùng → `UniqueViolation(UQ_LOCATIONS_CODE)`.
    fn update(
        &self,
        id: Uuid,
        patch: LocationPatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<LocationRecord>, RepoError>> + Send;

    /// Còn khu vực → `HasChildren(số khu vực)`.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<WarehouseDeletion, RepoError>> + Send;
}

pub trait ZoneRepo: Send + Sync {
    fn list(
        &self,
        filter: &ZoneFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<ZoneRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<ZoneRecord>, RepoError>> + Send;

    /// Kho không tồn tại → `ParentNotFound`; kho đang tắt → `ParentInactive`.
    /// Mã trùng trong kho → `UniqueViolation(UQ_ZONES_LOCATION_CODE)`.
    fn create(
        &self,
        zone: NewZone,
        actor: &str,
    ) -> impl Future<Output = Result<ChildWrite<ZoneRecord>, RepoError>> + Send;

    /// Bật lại (đang tắt → bật) khi kho đang tắt → `ParentInactive`.
    fn update(
        &self,
        id: Uuid,
        patch: ZonePatch,
        actor: &str,
    ) -> impl Future<Output = Result<ChildWrite<ZoneRecord>, RepoError>> + Send;

    /// Còn vị trí → `HasChildren(số vị trí)`.
    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<WarehouseDeletion, RepoError>> + Send;
}

pub trait BinRepo: Send + Sync {
    fn list(
        &self,
        filter: &BinFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<BinRecord>, RepoError>> + Send;

    fn find(&self, id: Uuid) -> impl Future<Output = Result<Option<BinRecord>, RepoError>> + Send;

    /// Khu vực không tồn tại → `ParentNotFound`; khu vực hoặc kho đang tắt → `ParentInactive`.
    /// Mã trùng trong khu vực → `UniqueViolation(UQ_BINS_ZONE_CODE)`.
    fn create(
        &self,
        bin: NewBin,
        actor: &str,
    ) -> impl Future<Output = Result<ChildWrite<BinRecord>, RepoError>> + Send;

    /// Bật lại (đang tắt → bật) khi khu vực hoặc kho đang tắt → `ParentInactive`.
    fn update(
        &self,
        id: Uuid,
        patch: BinPatch,
        actor: &str,
    ) -> impl Future<Output = Result<ChildWrite<BinRecord>, RepoError>> + Send;

    fn delete(
        &self,
        id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<WarehouseDeletion, RepoError>> + Send;
}
