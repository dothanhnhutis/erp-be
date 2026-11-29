//! Kho 3 cấp: kho (`/warehouse/locations`) → khu vực (`/warehouse/zones`) → vị trí (`/warehouse/bins`).
//!
//! Mã được service trim + viết hoa rồi kiểm tra định dạng; DTO chỉ chặn độ dài tên / địa chỉ.
//! Không có trường đổi cấp cha khi sửa (`deny_unknown_fields` → 422).

use chrono::{DateTime, Utc};
use domain::{
    entities::warehouse::{BinRecord, BinType, LocationRecord, ParentRef, ZoneRecord, ZoneType},
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::warehouse::{
        BinFilter, BinSort, LocationFilter, LocationSort, ZoneFilter, ZoneSort,
    },
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::{SortParam, normalize_search, page_request, sort_keys},
};

// ---------------------------------------------------------------- danh sách

/// `GET /warehouse/locations?page=&page_size=&q=&is_active=&usable=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct LocationListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong mã và tên.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub is_active: Option<bool>,
    /// Kho không có cấp trên: dùng được = đang bật.
    pub usable: Option<bool>,
    /// `cột[:asc|desc],...` (tối đa 3). Cột: `code` | `name` (mặc định asc), `created_at` |
    /// `updated_at` | `zone_count` (mặc định desc). Vắng mặt → `code:asc`.
    pub sort: Option<SortParam<LocationSort>>,
}

impl LocationListQuery {
    pub fn into_filter(self) -> (LocationFilter, PageRequest) {
        (
            LocationFilter {
                q: normalize_search(self.q),
                is_active: self.is_active,
                usable: self.usable,
                sort: sort_keys(self.sort, SortKey::new(LocationSort::Code, SortOrder::Asc)),
            },
            page_request(self.page, self.page_size),
        )
    }
}

/// `GET /warehouse/zones?page=&page_size=&q=&location_id=&zone_type=&is_active=&usable=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct ZoneListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub location_id: Option<Uuid>,
    pub zone_type: Option<ZoneType>,
    pub is_active: Option<bool>,
    /// Khu vực và kho đều đang bật.
    pub usable: Option<bool>,
    /// Cột: `code` | `name` | `zone_type` | `location_code` (mặc định asc), `created_at` |
    /// `updated_at` | `bin_count` (mặc định desc). Vắng mặt → `code:asc`.
    pub sort: Option<SortParam<ZoneSort>>,
}

impl ZoneListQuery {
    pub fn into_filter(self) -> (ZoneFilter, PageRequest) {
        (
            ZoneFilter {
                q: normalize_search(self.q),
                location_id: self.location_id,
                zone_type: self.zone_type,
                is_active: self.is_active,
                usable: self.usable,
                sort: sort_keys(self.sort, SortKey::new(ZoneSort::Code, SortOrder::Asc)),
            },
            page_request(self.page, self.page_size),
        )
    }
}

/// `GET /warehouse/bins?page=&page_size=&q=&location_id=&zone_id=&bin_type=&is_active=&usable=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct BinListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub location_id: Option<Uuid>,
    pub zone_id: Option<Uuid>,
    pub bin_type: Option<BinType>,
    pub is_active: Option<bool>,
    /// Vị trí, khu vực và kho đều đang bật — dùng cho ô chọn vị trí khi lập phiếu.
    pub usable: Option<bool>,
    /// Cột: `code` | `name` | `bin_type` | `zone_code` | `location_code` (mặc định asc),
    /// `created_at` | `updated_at` (mặc định desc). Vắng mặt → `code:asc`.
    pub sort: Option<SortParam<BinSort>>,
}

impl BinListQuery {
    pub fn into_filter(self) -> (BinFilter, PageRequest) {
        (
            BinFilter {
                q: normalize_search(self.q),
                location_id: self.location_id,
                zone_id: self.zone_id,
                bin_type: self.bin_type,
                is_active: self.is_active,
                usable: self.usable,
                sort: sort_keys(self.sort, SortKey::new(BinSort::Code, SortOrder::Asc)),
            },
            page_request(self.page, self.page_size),
        )
    }
}

// ---------------------------------------------------------------- ghi

/// `POST /warehouse/locations`
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateLocationRequest {
    pub code: String,
    #[validate(length(max = 150, message = "Tên tối đa 150 ký tự"))]
    pub name: String,
    #[validate(length(max = 500, message = "Địa chỉ tối đa 500 ký tự"))]
    pub address: Option<String>,
}

/// `PATCH /warehouse/locations/{id}`. Trường bỏ trống = giữ nguyên; `address: ""` = xoá địa chỉ.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateLocationRequest {
    pub code: Option<String>,
    #[validate(length(max = 150, message = "Tên tối đa 150 ký tự"))]
    pub name: Option<String>,
    #[validate(length(max = 500, message = "Địa chỉ tối đa 500 ký tự"))]
    pub address: Option<String>,
    pub is_active: Option<bool>,
}

/// `POST /warehouse/zones`
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateZoneRequest {
    pub location_id: Uuid,
    pub code: String,
    #[validate(length(max = 150, message = "Tên tối đa 150 ký tự"))]
    pub name: String,
    pub zone_type: ZoneType,
}

/// `PATCH /warehouse/zones/{id}`. Không chuyển được sang kho khác.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateZoneRequest {
    pub code: Option<String>,
    #[validate(length(max = 150, message = "Tên tối đa 150 ký tự"))]
    pub name: Option<String>,
    pub zone_type: Option<ZoneType>,
    pub is_active: Option<bool>,
}

/// `POST /warehouse/bins`
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateBinRequest {
    pub zone_id: Uuid,
    pub code: String,
    #[validate(length(max = 150, message = "Tên tối đa 150 ký tự"))]
    pub name: String,
    pub bin_type: BinType,
}

/// `PATCH /warehouse/bins/{id}`. Không chuyển được sang khu vực khác.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateBinRequest {
    pub code: Option<String>,
    #[validate(length(max = 150, message = "Tên tối đa 150 ký tự"))]
    pub name: Option<String>,
    pub bin_type: Option<BinType>,
    pub is_active: Option<bool>,
}

// ---------------------------------------------------------------- response

/// Cấp cha (kho / khu vực) kèm trong khu vực / vị trí.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ParentResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub is_active: bool,
}

impl From<ParentRef> for ParentResponse {
    fn from(p: ParentRef) -> Self {
        Self {
            id: p.id,
            code: p.code,
            name: p.name,
            is_active: p.is_active,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LocationResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    pub is_active: bool,
    /// Kho không có cấp trên → bằng `is_active`.
    pub is_usable: bool,
    pub zone_count: u64,
    pub bin_count: u64,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<LocationRecord> for LocationResponse {
    fn from(r: LocationRecord) -> Self {
        Self {
            id: r.id,
            code: r.code,
            name: r.name,
            address: r.address,
            is_active: r.is_active,
            is_usable: r.is_usable,
            zone_count: r.zone_count,
            bin_count: r.bin_count,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ZoneResponse {
    pub id: Uuid,
    pub location: ParentResponse,
    pub code: String,
    pub name: String,
    pub zone_type: ZoneType,
    pub is_active: bool,
    /// Khu vực và kho đều đang bật.
    pub is_usable: bool,
    pub bin_count: u64,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<ZoneRecord> for ZoneResponse {
    fn from(r: ZoneRecord) -> Self {
        Self {
            id: r.id,
            location: r.location.into(),
            code: r.code,
            name: r.name,
            zone_type: r.zone_type,
            is_active: r.is_active,
            is_usable: r.is_usable,
            bin_count: r.bin_count,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BinResponse {
    pub id: Uuid,
    pub location: ParentResponse,
    pub zone: ParentResponse,
    pub code: String,
    pub name: String,
    pub bin_type: BinType,
    pub is_active: bool,
    /// Vị trí, khu vực và kho đều đang bật.
    pub is_usable: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<BinRecord> for BinResponse {
    fn from(r: BinRecord) -> Self {
        Self {
            id: r.id,
            location: r.location.into(),
            zone: r.zone.into(),
            code: r.code,
            name: r.name,
            bin_type: r.bin_type,
            is_active: r.is_active,
            is_usable: r.is_usable,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_queries_default_to_code_asc_and_parse_filters() {
        let q: LocationListQuery = serde_json::from_value(json!({})).unwrap();
        assert!(q.validate().is_ok());
        let (f, page) = q.into_filter();
        assert_eq!(f.sort, [SortKey::new(LocationSort::Code, SortOrder::Asc)]);
        assert_eq!((page.page, page.page_size), (1, 20));

        let q: ZoneListQuery = serde_json::from_value(json!({
            "zone_type": "SEMI_FINISHED", "usable": true, "sort": "location_code,bin_count", "q": "  a1 "
        }))
        .unwrap();
        let (f, _) = q.into_filter();
        assert_eq!(f.zone_type, Some(ZoneType::SemiFinished));
        assert_eq!(f.usable, Some(true));
        assert_eq!(f.q.as_deref(), Some("a1"));
        assert_eq!(
            f.sort,
            [
                SortKey::new(ZoneSort::LocationCode, SortOrder::Asc),
                SortKey::new(ZoneSort::BinCount, SortOrder::Desc),
            ]
        );

        let q: BinListQuery = serde_json::from_value(json!({})).unwrap();
        assert_eq!(
            q.into_filter().0.sort,
            [SortKey::new(BinSort::Code, SortOrder::Asc)]
        );

        assert!(serde_json::from_value::<BinListQuery>(json!({ "bin_type": "KHAC" })).is_err());
        assert!(serde_json::from_value::<BinListQuery>(json!({ "sort": "zone_count" })).is_err());
        let q: BinListQuery = serde_json::from_value(json!({ "page_size": 101 })).unwrap();
        assert!(q.validate().is_err());
    }

    #[test]
    fn update_requests_cannot_move_to_another_parent() {
        let id = Uuid::now_v7();
        assert!(serde_json::from_value::<UpdateZoneRequest>(json!({ "location_id": id })).is_err());
        assert!(serde_json::from_value::<UpdateBinRequest>(json!({ "zone_id": id })).is_err());
        let ok: UpdateBinRequest = serde_json::from_value(json!({ "is_active": false })).unwrap();
        assert_eq!(ok.is_active, Some(false));
    }

    #[test]
    fn name_and_address_length_limits() {
        let req = CreateLocationRequest {
            code: "KHO01".into(),
            name: "ê".repeat(150),
            address: Some("a".repeat(500)),
        };
        assert!(req.validate().is_ok());
        let req = CreateLocationRequest {
            name: "a".repeat(151),
            ..req
        };
        assert!(req.validate().is_err());
    }
}
