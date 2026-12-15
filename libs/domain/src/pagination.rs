use serde::{Deserialize, de::DeserializeOwned};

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
    pub fn as_sql(self) -> &'static str {
        match self {
            SortOrder::Asc => "ASC",
            SortOrder::Desc => "DESC",
        }
    }
}

pub const MAX_SORT_KEYS: usize = 3;

pub trait SortField: Copy + Eq + DeserializeOwned {
    fn default_order(self) -> SortOrder;
}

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
