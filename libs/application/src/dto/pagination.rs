//! Phân trang offset cho API danh sách.
//!
//! Query: `?page=1&page_size=20`. Response:
//! `{"items": [...], "pagination": {"page", "page_size", "total", "total_pages"}}`.
//!
//! Mở rộng cho bảng lớn sau này (hoá đơn, phiếu kho...): thêm `cursor` vào query và
//! `next_cursor` / `prev_cursor` vào `pagination` — chỉ THÊM trường, client cũ không vỡ.
//! Thứ tự danh sách luôn có `id` làm tiêu chí phụ nên `(giá trị sort, id)` dùng được làm cursor.

use chrono::{DateTime, SubsecRound, Utc};
use domain::pagination::PageRequest;
use serde::{Serialize, Serializer};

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

    #[test]
    fn search_is_trimmed_and_blank_means_none() {
        assert_eq!(normalize_search(Some("  an ".into())), Some("an".into()));
        assert_eq!(normalize_search(Some("   ".into())), None);
        assert_eq!(normalize_search(None), None);
    }
}
