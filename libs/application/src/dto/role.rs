use chrono::{DateTime, Utc};
use domain::{
    entities::role::{RoleRecord, RoleStatus},
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::{PermissionInfo, RoleFilter, RoleSort},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::{SortParam, normalize_search, page_request, sort_keys},
    user::RoleRefResponse,
};

/// Khớp cột `roles.name VARCHAR(255)` (tính theo ký tự).
pub const ROLE_NAME_MAX_CHARS: usize = 255;

/// `GET /roles?page=&page_size=&q=&status=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct RoleListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong tên vai trò.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<RoleStatus>,
    /// `cột[:asc|desc],...` (tối đa 3). Cột: `name` | `status` (mặc định asc), `created_at` |
    /// `updated_at` | `user_count` | `permission_count` (mặc định desc). Vắng mặt → `name:asc`.
    pub sort: Option<SortParam<RoleSort>>,
}

impl RoleListQuery {
    pub fn into_filter(self) -> (RoleFilter, PageRequest) {
        (
            RoleFilter {
                q: normalize_search(self.q),
                status: self.status,
                sort: sort_keys(self.sort, SortKey::new(RoleSort::Name, SortOrder::Asc)),
            },
            page_request(self.page, self.page_size),
        )
    }
}

/// Một dòng trong danh sách vai trò.
#[derive(Debug, Serialize)]
pub struct RoleSummaryResponse {
    pub id: Uuid,
    pub code: Option<String>,
    pub name: String,
    pub description: String,
    pub status: RoleStatus,
    pub is_system: bool,
    pub permission_count: usize,
    /// Số người dùng (chưa xoá) đang được gán.
    pub user_count: u64,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<RoleRecord> for RoleSummaryResponse {
    fn from(r: RoleRecord) -> Self {
        Self {
            is_system: r.is_system(),
            permission_count: r.permission_codes.len(),
            id: r.id,
            code: r.code,
            name: r.name,
            description: r.description,
            status: r.status,
            user_count: r.user_count,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// Chi tiết vai trò: như dòng danh sách, kèm mã quyền và các vai trò người giữ vai trò này
/// được gán cho người khác (cạnh trực tiếp; bắc cầu khi xét quyền gán).
#[derive(Debug, Serialize)]
pub struct RoleDetailResponse {
    #[serde(flatten)]
    pub summary: RoleSummaryResponse,
    pub permission_codes: Vec<String>,
    pub grantable_roles: Vec<RoleRefResponse>,
}

impl From<RoleRecord> for RoleDetailResponse {
    fn from(mut r: RoleRecord) -> Self {
        let permission_codes = r.permission_codes.clone();
        let grantable_roles = std::mem::take(&mut r.grantable_roles)
            .into_iter()
            .map(Into::into)
            .collect();
        Self {
            summary: r.into(),
            permission_codes,
            grantable_roles,
        }
    }
}

/// `POST /roles`
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateRoleRequest {
    #[validate(length(max = 255, message = "Tên vai trò tối đa 255 ký tự"))]
    pub name: String,
    #[validate(length(max = 1000, message = "Mô tả tối đa 1000 ký tự"))]
    pub description: Option<String>,
    pub permission_codes: Vec<String>,
    /// Vai trò người giữ vai trò này được gán cho người khác.
    #[serde(default)]
    pub grantable_role_ids: Vec<Uuid>,
}

/// `PATCH /roles/{id}`. Trường bỏ trống = giữ nguyên; `permission_codes` / `grantable_role_ids`
/// thay toàn bộ.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateRoleRequest {
    #[validate(length(max = 255, message = "Tên vai trò tối đa 255 ký tự"))]
    pub name: Option<String>,
    #[validate(length(max = 1000, message = "Mô tả tối đa 1000 ký tự"))]
    pub description: Option<String>,
    pub status: Option<RoleStatus>,
    pub permission_codes: Option<Vec<String>>,
    /// Thay toàn bộ danh sách vai trò được gán.
    pub grantable_role_ids: Option<Vec<Uuid>>,
}

#[derive(Debug, Serialize)]
pub struct PermissionResponse {
    pub code: String,
    pub description: String,
}

impl From<PermissionInfo> for PermissionResponse {
    fn from(p: PermissionInfo) -> Self {
        Self {
            code: p.code,
            description: p.description,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_query_defaults_and_bounds() {
        let q: RoleListQuery = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(q.validate().is_ok());
        let (filter, page) = q.into_filter();
        assert_eq!(filter.sort, [SortKey::new(RoleSort::Name, SortOrder::Asc)]);
        assert_eq!((page.page, page.page_size), (1, 20));

        for bad in [
            serde_json::json!({ "page": 0 }),
            serde_json::json!({ "page_size": 0 }),
            serde_json::json!({ "page_size": 101 }),
            serde_json::json!({ "page": 10001 }),
        ] {
            let q: RoleListQuery = serde_json::from_value(bad.clone()).unwrap();
            assert!(q.validate().is_err(), "{bad}");
        }

        let q: RoleListQuery =
            serde_json::from_value(serde_json::json!({ "sort": "user_count,name", "q": "  kế " }))
                .unwrap();
        let (filter, _) = q.into_filter();
        assert_eq!(
            filter.sort,
            [
                SortKey::new(RoleSort::UserCount, SortOrder::Desc),
                SortKey::new(RoleSort::Name, SortOrder::Asc),
            ]
        );
        assert_eq!(filter.q.as_deref(), Some("kế"));
    }
}
