use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::warehouse::{BinRecord, BinType, LocationRecord, ZoneRecord, ZoneType},
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

pub const UQ_LOCATIONS_CODE: &str = "uq_locations_code";
pub const UQ_ZONES_LOCATION_CODE: &str = "uq_warehouse_zones_location_id_code";
pub const UQ_BINS_ZONE_CODE: &str = "uq_storage_bins_zone_id_code";
pub const FK_ZONES_LOCATION: &str = "fk_warehouse_zones_location_id";
pub const FK_BINS_ZONE: &str = "fk_storage_bins_zone_id";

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

#[derive(Debug, Clone)]
pub struct NewLocation {
    pub code: String,
    pub name: String,
    pub address: Option<String>,
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildWrite<T> {
    Done(T),
    NotFound,
    ParentNotFound,
    ParentInactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarehouseDeletion {
    Deleted,
    NotFound,
    HasChildren(u64),
    Referenced,
}

pub trait LocationRepo: Send + Sync {
    fn list(
        &self,
        filter: &LocationFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<LocationRecord>, RepoError>> + Send;

    fn find(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<LocationRecord>, RepoError>> + Send;

    fn create(
        &self,
        location: NewLocation,
        actor: &str,
    ) -> impl Future<Output = Result<LocationRecord, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: LocationPatch,
        actor: &str,
    ) -> impl Future<Output = Result<Option<LocationRecord>, RepoError>> + Send;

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

    fn create(
        &self,
        zone: NewZone,
        actor: &str,
    ) -> impl Future<Output = Result<ChildWrite<ZoneRecord>, RepoError>> + Send;

    fn update(
        &self,
        id: Uuid,
        patch: ZonePatch,
        actor: &str,
    ) -> impl Future<Output = Result<ChildWrite<ZoneRecord>, RepoError>> + Send;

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

    fn create(
        &self,
        bin: NewBin,
        actor: &str,
    ) -> impl Future<Output = Result<ChildWrite<BinRecord>, RepoError>> + Send;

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
