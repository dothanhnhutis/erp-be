//! Phân trang offset + sắp xếp cho API danh sách.
//!
//! Query: `?page=1&page_size=20&sort=status,created_at:desc`. Response:
//! `{"items": [...], "pagination": {"page", "page_size", "total", "total_pages"}}`.
//!
//! Mở rộng cho bảng lớn sau này (hoá đơn, phiếu kho...): thêm `cursor` vào query và
//! `next_cursor` / `prev_cursor` vào `pagination` — chỉ THÊM trường, client cũ không vỡ.
//! Thứ tự danh sách luôn có `id` làm tiêu chí phụ nên `(giá trị sort, id)` dùng được làm cursor.

use chrono::{DateTime, SubsecRound, Utc};
use domain::pagination::{MAX_SORT_KEYS, PageRequest, SortField, SortKey, SortOrder};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, IntoDeserializer},
};

pub const DEFAULT_PAGE_SIZE: u32 = 20;
pub const MAX_PAGE_SIZE: u32 = 100;
/// Chặn OFFSET quá sâu (quét bỏ hàng trăm nghìn dòng).
pub const MAX_PAGE: u32 = 10_000;

pub const PAGE_RANGE_MESSAGE: &str = "Số trang phải từ 1 đến 10000";
pub const PAGE_SIZE_RANGE_MESSAGE: &str = "Số dòng mỗi trang phải từ 1 đến 100";

/// Trang từ query (đã qua `#[validate(range)]` ở DTO), điền mặc định.
pub fn page_request(page: Option<u32>, page_size: Option<u32>) -> PageRequest {
    PageRequest {
        page: page.unwrap_or(1),
        page_size: page_size.unwrap_or(DEFAULT_PAGE_SIZE),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PaginationMeta {
    pub page: u32,
    pub page_size: u32,
    pub total: u64,
    pub total_pages: u64,
}

impl PaginationMeta {
    pub fn new(req: PageRequest, total: u64) -> Self {
        Self {
            page: req.page,
            page_size: req.page_size,
            total,
            total_pages: total.div_ceil(u64::from(req.page_size.max(1))),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub pagination: PaginationMeta,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, req: PageRequest, total: u64) -> Self {
        Self {
            items,
            pagination: PaginationMeta::new(req, total),
        }
    }
}

/// `?sort=cột[:asc|desc],...`: tối đa `MAX_SORT_KEYS` cột, không lặp, theo độ ưu tiên giảm dần.
/// Bỏ hướng → hướng mặc định của cột (`SortField::default_order`). Chuỗi rỗng → không có khoá
/// (dùng mặc định của danh sách). Sai cú pháp → lỗi deserialize (API trả 400).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortParam<F>(Vec<SortKey<F>>);

impl<F: SortField> SortParam<F> {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(Self(Vec::new()));
        }
        let mut keys: Vec<SortKey<F>> = Vec::new();
        for part in raw.split(',') {
            let (name, dir) = match part.split_once(':') {
                Some((name, dir)) => (name.trim(), Some(dir.trim())),
                None => (part.trim(), None),
            };
            if name.is_empty() {
                return Err("sort: thiếu tên cột (vd sort=status,created_at:desc)".into());
            }
            let field = F::deserialize(IntoDeserializer::<de::value::Error>::into_deserializer(name))
                .map_err(|_| format!("sort: không sắp xếp được theo cột '{name}'"))?;
            let order = match dir {
                None => field.default_order(),
                Some(d) if d.eq_ignore_ascii_case("asc") => SortOrder::Asc,
                Some(d) if d.eq_ignore_ascii_case("desc") => SortOrder::Desc,
                Some(d) => {
                    return Err(format!(
                        "sort: hướng '{d}' của cột '{name}' không hợp lệ (asc hoặc desc)"
                    ));
                }
            };
            if keys.iter().any(|k| k.field == field) {
                return Err(format!("sort: cột '{name}' bị lặp"));
            }
            keys.push(SortKey::new(field, order));
            if keys.len() > MAX_SORT_KEYS {
                return Err(format!("sort: tối đa {MAX_SORT_KEYS} cột"));
            }
        }
        Ok(Self(keys))
    }
}

impl<'de, F: SortField> Deserialize<'de> for SortParam<F> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

/// Khoá sắp xếp từ query; vắng mặt hoặc rỗng → `default`.
pub fn sort_keys<F>(sort: Option<SortParam<F>>, default: SortKey<F>) -> Vec<SortKey<F>> {
    match sort {
        Some(SortParam(keys)) if !keys.is_empty() => keys,
        _ => vec![default],
    }
}

/// Chuỗi tìm kiếm: trim; rỗng → không lọc.
pub fn normalize_search(q: Option<String>) -> Option<String> {
    q.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// Như `serialize_dt_to_3millis` nhưng cho trường có thể rỗng.
pub(crate) fn serialize_opt_dt_to_3millis<S>(
    dt: &Option<DateTime<Utc>>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match dt {
        Some(dt) => serializer.serialize_str(
            &dt.round_subsecs(3)
                .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                .to_string(),
        ),
        None => serializer.serialize_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_total_pages() {
        let req = page_request(None, None);
        assert_eq!((req.page, req.page_size), (1, DEFAULT_PAGE_SIZE));

        let meta = |total| PaginationMeta::new(page_request(Some(2), Some(20)), total);
        assert_eq!(meta(0).total_pages, 0);
        assert_eq!(meta(20).total_pages, 1);
        assert_eq!(meta(21).total_pages, 2);
        assert_eq!(meta(134).total_pages, 7);
        assert_eq!(meta(134).page, 2);
    }

    #[test]
    fn page_serializes_with_pagination_envelope() {
        let page = Page::new(vec![1, 2], page_request(Some(3), Some(2)), 7);
        assert_eq!(
            serde_json::to_value(&page).unwrap(),
            serde_json::json!({
                "items": [1, 2],
                "pagination": { "page": 3, "page_size": 2, "total": 7, "total_pages": 4 }
            })
        );
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Col {
        CreatedAt,
        Name,
        Status,
        Total,
    }

    impl SortField for Col {
        fn default_order(self) -> SortOrder {
            match self {
                Col::CreatedAt | Col::Total => SortOrder::Desc,
                Col::Name | Col::Status => SortOrder::Asc,
            }
        }
    }

    fn keys(raw: &str) -> Result<Vec<(Col, SortOrder)>, String> {
        SortParam::<Col>::parse(raw).map(|p| p.0.into_iter().map(|k| (k.field, k.order)).collect())
    }

    #[test]
    fn sort_parses_columns_in_priority_order() {
        use SortOrder::{Asc, Desc};
        assert_eq!(keys("status,created_at:desc"), Ok(vec![(Col::Status, Asc), (Col::CreatedAt, Desc)]));
        // Bỏ hướng → hướng mặc định của từng cột; khoảng trắng và hoa/thường của hướng được bỏ qua.
        assert_eq!(keys(" created_at , name "), Ok(vec![(Col::CreatedAt, Desc), (Col::Name, Asc)]));
        assert_eq!(keys("created_at:ASC, name : desc"), Ok(vec![(Col::CreatedAt, Asc), (Col::Name, Desc)]));
        assert_eq!(keys("  "), Ok(vec![]));
    }

    #[test]
    fn sort_rejects_bad_input() {
        for bad in [
            "password_hash",
            "Name",
            "created_at:up",
            "name:",
            "name:asc:desc",
            "name,name:desc",
            "name,,status",
            ",name",
            "name,status,created_at,total",
        ] {
            assert!(keys(bad).is_err(), "{bad}");
        }
        assert!(keys("name,status,created_at").is_ok());
    }

    #[test]
    fn sort_deserializes_from_string_and_falls_back_to_default() {
        let parsed: Option<SortParam<Col>> = serde_json::from_value(serde_json::json!("total")).unwrap();
        let default = SortKey::new(Col::Name, SortOrder::Asc);
        assert_eq!(sort_keys(parsed, default), [SortKey::new(Col::Total, SortOrder::Desc)]);
        assert_eq!(sort_keys(None, default), [default]);
        assert_eq!(sort_keys(Some(SortParam::parse("").unwrap()), default), [default]);

        let err = serde_json::from_value::<SortParam<Col>>(serde_json::json!("name,name"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("bị lặp"), "{err}");
    }

    #[test]
    fn search_is_trimmed_and_blank_means_none() {
        assert_eq!(normalize_search(Some("  an ".into())), Some("an".into()));
        assert_eq!(normalize_search(Some("   ".into())), None);
        assert_eq!(normalize_search(None), None);
    }
}
