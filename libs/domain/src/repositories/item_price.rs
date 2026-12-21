use chrono::NaiveDate;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemType,
        item_price::{ItemPrice, ItemPriceHistory, LastOrderPrice},
    },
    pagination::{PageRequest, Paged, SortField, SortKey, SortOrder},
    repositories::RepoError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemPriceSort {
    ItemCode,
    ItemName,
    LastPurchasedAt,
    LastPrice,
    StockQty,
}

impl SortField for ItemPriceSort {
    fn default_order(self) -> SortOrder {
        match self {
            ItemPriceSort::ItemCode | ItemPriceSort::ItemName => SortOrder::Asc,
            ItemPriceSort::LastPurchasedAt | ItemPriceSort::LastPrice | ItemPriceSort::StockQty => {
                SortOrder::Desc
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ItemPriceFilter {
    pub q: Option<String>,
    pub item_type: Option<ItemType>,
    pub vendor_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub priced_only: bool,
    pub include_inactive: bool,
    pub sort: Vec<SortKey<ItemPriceSort>>,
}

#[derive(Debug, Clone, Default)]
pub struct PriceHistoryFilter {
    pub vendor_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
}

pub trait ItemPriceRepo: Send + Sync {
    fn list(
        &self,
        filter: &ItemPriceFilter,
        page: PageRequest,
    ) -> impl Future<Output = Result<Paged<ItemPrice>, RepoError>> + Send;

    fn history(
        &self,
        item_id: Uuid,
        filter: &PriceHistoryFilter,
    ) -> impl Future<Output = Result<Option<ItemPriceHistory>, RepoError>> + Send;

    fn last_order_price(
        &self,
        item_id: Uuid,
        vendor_id: Uuid,
    ) -> impl Future<Output = Result<Option<LastOrderPrice>, RepoError>> + Send;
}
