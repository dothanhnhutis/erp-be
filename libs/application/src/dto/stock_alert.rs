//! Cảnh báo kho: `/stock/alerts/expiring`, `/retest-due`, `/low-stock`, `/summary`.
//!
//! Số lượng theo đơn vị chính của hàng (`item.base_uom_code`); giá trị bằng VND.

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

/// `GET /stock/alerts/expiring?within_days=&location_id=&item_type=&item_id=&status=&expired=&page=&page_size=`
#[derive(Debug, Deserialize, Validate)]
pub struct ExpiringAlertQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Hạn dùng trong vòng bao nhiêu ngày (gồm lô đã hết hạn). Vắng = ngưỡng riêng của từng
    /// hàng, không có thì mặc định cấu hình.
    #[validate(range(min = 0, max = 3650, message = "Số ngày phải từ 0 đến 3650"))]
    pub within_days: Option<i32>,
    /// Chỉ tính tồn ở kho này.
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub item_id: Option<Uuid>,
    pub status: Option<LotStatus>,
    /// `true` = chỉ lô đã hết hạn, `false` = chỉ lô chưa hết hạn.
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

/// `GET /stock/alerts/retest-due?within_days=&location_id=&item_type=&item_id=&page=&page_size=`
#[derive(Debug, Deserialize, Validate)]
pub struct RetestAlertQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Ngày kiểm lại trong vòng bao nhiêu ngày (gồm lô đã quá ngày). Vắng = mặc định cấu hình.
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

/// `GET /stock/alerts/low-stock?location_id=&item_type=&page=&page_size=`
#[derive(Debug, Deserialize, Validate)]
pub struct LowStockAlertQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Chỉ lọc phần tồn; PO đang về tính chung mọi kho (PO chưa gắn kho).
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

/// Lô sắp / đã hết hạn còn tồn.
#[derive(Debug, Serialize)]
pub struct ExpiringLotResponse {
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    /// Số ngày tới hạn dùng; ≤ 0 = đã hết hạn.
    pub days_left: i32,
    /// Ngưỡng đã áp cho lô này.
    pub warning_days: i32,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    /// Vị trí còn tồn (trong kho đang lọc).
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

/// Lô đã duyệt còn tồn, đến / sắp đến ngày kiểm lại.
#[derive(Debug, Serialize)]
pub struct RetestDueLotResponse {
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub retest_date: NaiveDate,
    /// Số ngày tới ngày kiểm lại; ≤ 0 = đã đến / quá ngày.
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

/// Hàng dưới tồn tối thiểu.
#[derive(Debug, Serialize)]
pub struct LowStockItemResponse {
    pub item: ItemRefResponse,
    pub min_stock_qty_base: Decimal,
    pub reorder_qty_base: Option<Decimal>,
    /// Lô đã duyệt, chưa hết hạn.
    pub released_qty_base: Decimal,
    /// Lô chờ QC, chưa hết hạn.
    pub quarantine_qty_base: Decimal,
    /// PO đã xác nhận còn chưa nhận đủ.
    pub on_order_qty_base: Decimal,
    /// = đã duyệt + chờ QC + PO đang về.
    pub available_qty_base: Decimal,
    pub shortage_qty_base: Decimal,
    /// Lượng thiếu, nhưng không ít hơn lượng đặt gợi ý.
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

/// `GET /stock/alerts/summary`: số đếm cho huy hiệu (mọi kho, ngưỡng mặc định của từng hàng).
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct AlertSummaryResponse {
    pub expired: u64,
    pub expiring: u64,
    pub retest_due: u64,
    pub low_stock: u64,
    /// Ngưỡng mặc định đang áp (hàng không đặt ngưỡng riêng).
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
