//! Phân trang dùng chung cho tầng repository (không phụ thuộc HTTP).
//!
//! Hiện dùng offset (`page`, `page_size`) cho bảng nhỏ (user, role). Thứ tự luôn có `id` làm
//! tiêu chí phụ (UUID v7 tăng theo thời gian) → kết quả xác định, và `(giá trị sort, id)` sẵn
//! sàng làm khoá cursor keyset khi thêm bảng lớn (hoá đơn, phiếu kho...).
//!
//! Sắp xếp nhiều cột (`Vec<SortKey>`): khi làm cursor, các cột có thể khác hướng nên KHÔNG
//! dùng được so sánh tuple `(a, b, id) > (x, y, z)`; phải dựng điều kiện lồng nhau từ chính
//! danh sách khoá: `a > x OR (a = x AND (b < y OR (b = y AND id > z)))`. Bảng lớn nên chỉ cho
//! phép vài tổ hợp sort có index tương ứng.

use serde::{Deserialize, de::DeserializeOwned};

/// Trang yêu cầu đã được kiểm tra ở tầng application (`page ≥ 1`, `page_size` trong giới hạn).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRequest {
    pub page: u32,
    pub page_size: u32,
}

impl PageRequest {
    pub fn offset(&self) -> i64 {
        (i64::from(self.page.max(1)) - 1) * i64::from(self.page_size)
    }

    pub fn limit(&self) -> i64 {
        i64::from(self.page_size)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortOrder {
    Asc,
    Desc,
}

impl SortOrder {
    /// Fragment SQL tĩnh — không bao giờ nối chuỗi từ input.
    pub fn as_sql(self) -> &'static str {
        match self {
            SortOrder::Asc => "ASC",
            SortOrder::Desc => "DESC",
        }
    }
}

/// Số cột sắp xếp tối đa trong một yêu cầu.
pub const MAX_SORT_KEYS: usize = 3;

/// Cột được phép sắp xếp của một bảng (danh sách trắng). Tên serde là tên client gửi lên;
/// repo ánh xạ từng biến thể sang fragment SQL tĩnh.
pub trait SortField: Copy + Eq + DeserializeOwned {
    /// Hướng khi client không ghi, vd `?sort=created_at` → mới nhất trước.
    fn default_order(self) -> SortOrder;
}

/// Một cột trong thứ tự sắp xếp; danh sách khoá xếp theo độ ưu tiên giảm dần.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortKey<F> {
    pub field: F,
    pub order: SortOrder,
}

impl<F> SortKey<F> {
    pub const fn new(field: F, order: SortOrder) -> Self {
        Self { field, order }
    }
}

/// Một trang kết quả + tổng số dòng khớp bộ lọc.
#[derive(Debug, Clone)]
pub struct Paged<T> {
    pub items: Vec<T>,
    pub total: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_starts_at_zero() {
        let p = |page, page_size| PageRequest { page, page_size };
        assert_eq!(p(1, 20).offset(), 0);
        assert_eq!(p(3, 20).offset(), 40);
        assert_eq!(p(3, 20).limit(), 20);
        assert_eq!(p(0, 20).offset(), 0);
    }
}
