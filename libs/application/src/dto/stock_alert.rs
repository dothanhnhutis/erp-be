use chrono::NaiveDate;
use domain::{
    entities::{
        item::ItemType,
        stock::LotStatus,
        stock_alert::{AlertCounts, AlertSettings, ExpiringLot, LowStockItem, RetestDueLot},
    },
    pagination::PageRequest,
    repositories::stock_alert::{ExpiringFilter, LowStockFilter, RetestFilter},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    pagination::page_request,
    purchasing::ItemRefResponse,
    stock::{LotBalanceResponse, LotSummaryResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct ExpiringAlertQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(range(min = 0, max = 3650, message = "Số ngày phải từ 0 đến 3650"))]
    pub within_days: Option<i32>,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub item_id: Option<Uuid>,
    pub status: Option<LotStatus>,
    pub expired: Option<bool>,
}

impl ExpiringAlertQuery {
    pub fn into_filter(self) -> (ExpiringFilter, PageRequest) {
        (
            ExpiringFilter {
                within_days: self.within_days,
                location_id: self.location_id,
                item_type: self.item_type,
                item_id: self.item_id,
                status: self.status,
                expired: self.expired,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct RetestAlertQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(range(min = 0, max = 3650, message = "Số ngày phải từ 0 đến 3650"))]
    pub within_days: Option<i32>,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub item_id: Option<Uuid>,
}

impl RetestAlertQuery {
    pub fn into_filter(self) -> (RetestFilter, PageRequest) {
        (
            RetestFilter {
                within_days: self.within_days,
                location_id: self.location_id,
                item_type: self.item_type,
                item_id: self.item_id,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct LowStockAlertQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
}

impl LowStockAlertQuery {
    pub fn into_filter(self) -> (LowStockFilter, PageRequest) {
        (
            LowStockFilter {
                location_id: self.location_id,
                item_type: self.item_type,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Serialize)]
pub struct ExpiringLotResponse {
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub days_left: i32,
    pub warning_days: i32,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    pub balances: Vec<LotBalanceResponse>,
}

impl From<ExpiringLot> for ExpiringLotResponse {
    fn from(e: ExpiringLot) -> Self {
        Self {
            item: e.item.into(),
            lot: e.lot.into(),
            days_left: e.days_left,
            warning_days: e.warning_days,
            qty_base: e.qty_base.normalize(),
            value_vnd: e.value_vnd.normalize(),
            balances: e.balances.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RetestDueLotResponse {
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub retest_date: NaiveDate,
    pub days_left: i32,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    pub balances: Vec<LotBalanceResponse>,
}

impl From<RetestDueLot> for RetestDueLotResponse {
    fn from(r: RetestDueLot) -> Self {
        Self {
            item: r.item.into(),
            lot: r.lot.into(),
            retest_date: r.retest_date,
            days_left: r.days_left,
            qty_base: r.qty_base.normalize(),
            value_vnd: r.value_vnd.normalize(),
            balances: r.balances.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LowStockItemResponse {
    pub item: ItemRefResponse,
    pub min_stock_qty_base: Decimal,
    pub reorder_qty_base: Option<Decimal>,
    pub released_qty_base: Decimal,
    pub quarantine_qty_base: Decimal,
    pub on_order_qty_base: Decimal,
    pub available_qty_base: Decimal,
    pub shortage_qty_base: Decimal,
    pub suggested_order_qty_base: Decimal,
}

impl From<LowStockItem> for LowStockItemResponse {
    fn from(l: LowStockItem) -> Self {
        Self {
            available_qty_base: l.available_qty_base().normalize(),
            shortage_qty_base: l.shortage_qty_base().normalize(),
            suggested_order_qty_base: l.suggested_order_qty_base().normalize(),
            item: l.item.into(),
            min_stock_qty_base: l.min_stock_qty_base.normalize(),
            reorder_qty_base: l.reorder_qty_base.map(|d| d.normalize()),
            released_qty_base: l.released_qty_base.normalize(),
            quarantine_qty_base: l.quarantine_qty_base.normalize(),
            on_order_qty_base: l.on_order_qty_base.normalize(),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct AlertSummaryResponse {
    pub expired: u64,
    pub expiring: u64,
    pub retest_due: u64,
    pub low_stock: u64,
    pub expiry_warning_days: i32,
    pub retest_warning_days: i32,
}

impl AlertSummaryResponse {
    pub fn new(c: AlertCounts, settings: AlertSettings) -> Self {
        Self {
            expired: c.expired,
            expiring: c.expiring,
            retest_due: c.retest_due,
            low_stock: c.low_stock,
            expiry_warning_days: settings.expiry_warning_days,
            retest_warning_days: settings.retest_warning_days,
        }
    }
}
