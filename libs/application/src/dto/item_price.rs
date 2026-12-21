use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        item::ItemType,
        item_price::{
            ItemPrice, ItemPriceHistory, LastOrderPrice, PriceRange, PriceUnit, PurchasePoint,
            with_vat,
        },
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::item_price::{ItemPriceFilter, ItemPriceSort, PriceHistoryFilter},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::{
    auth::serialize_dt_to_3millis,
    pagination::{SortParam, normalize_search, page_request, sort_keys},
    purchasing::{ItemRefResponse, VendorRefResponse},
};

const PRICE_DP: u32 = 4;

fn money(v: Decimal) -> Decimal {
    v.round_dp(PRICE_DP).normalize()
}

#[derive(Debug, Deserialize, Validate)]
pub struct ItemPriceListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub item_type: Option<ItemType>,
    pub vendor_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub priced_only: Option<bool>,
    pub include_inactive: Option<bool>,
    pub sort: Option<SortParam<ItemPriceSort>>,
}

impl ItemPriceListQuery {
    pub fn into_filter(self) -> (ItemPriceFilter, PageRequest) {
        (
            ItemPriceFilter {
                q: normalize_search(self.q),
                item_type: self.item_type,
                vendor_id: self.vendor_id,
                date_from: self.date_from,
                date_to: self.date_to,
                priced_only: self.priced_only.unwrap_or(false),
                include_inactive: self.include_inactive.unwrap_or(false),
                sort: sort_keys(
                    self.sort,
                    SortKey::new(ItemPriceSort::ItemCode, SortOrder::Asc),
                ),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct PriceHistoryQuery {
    pub vendor_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
}

impl From<PriceHistoryQuery> for PriceHistoryFilter {
    fn from(q: PriceHistoryQuery) -> Self {
        Self {
            vendor_id: q.vendor_id,
            date_from: q.date_from,
            date_to: q.date_to,
        }
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct LastOrderPriceQuery {
    pub item_id: Uuid,
    pub vendor_id: Uuid,
}

#[derive(Debug, Serialize)]
pub struct PriceUnitResponse {
    pub code: String,
    pub name: String,
    pub base_per_unit: Decimal,
}

impl From<&PriceUnit> for PriceUnitResponse {
    fn from(u: &PriceUnit) -> Self {
        Self {
            code: u.code.clone(),
            name: u.name.clone(),
            base_per_unit: u.base_per_unit.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PurchaseOrderRefResponse {
    pub id: Uuid,
    pub po_number: String,
}

#[derive(Debug, Serialize)]
pub struct PricedLotResponse {
    pub id: Uuid,
    pub lot_code: String,
    pub unit_cost_vnd: Decimal,
    pub unit_cost_vnd_with_vat: Decimal,
}

#[derive(Debug, Serialize)]
pub struct PurchasePointResponse {
    pub gr_line_id: Uuid,
    pub gr_id: Uuid,
    pub gr_number: String,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
    pub purchase_order: Option<PurchaseOrderRefResponse>,
    pub vendor: Option<VendorRefResponse>,
    pub seller_name: Option<String>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub unit_price_vnd: Decimal,
    pub unit_price_vnd_with_vat: Decimal,
    pub vat_rate_pct: Decimal,
    pub lot: Option<PricedLotResponse>,
}

impl PurchasePointResponse {
    fn new(p: PurchasePoint, unit: &PriceUnit) -> Self {
        let price_vnd = unit.price(p.price_base_vnd());
        let vat = p.vat_rate_pct;
        Self {
            gr_line_id: p.gr_line_id,
            gr_id: p.gr_id,
            gr_number: p.gr_number,
            received_at: p.received_at,
            purchase_order: p.purchase_order.map(|o| PurchaseOrderRefResponse {
                id: o.id,
                po_number: o.po_number,
            }),
            vendor: p.vendor.map(Into::into),
            seller_name: p.seller_name,
            currency: p.currency,
            exchange_rate: p.exchange_rate.normalize(),
            qty: money(unit.qty(p.qty_base)),
            unit_price: money(unit.price(p.price_base)),
            unit_price_vnd: money(price_vnd),
            unit_price_vnd_with_vat: money(with_vat(price_vnd, vat)),
            vat_rate_pct: vat.normalize(),
            lot: p.lot.map(|l| {
                let cost = unit.price(l.unit_cost_vnd);
                PricedLotResponse {
                    id: l.id,
                    lot_code: l.lot_code,
                    unit_cost_vnd: money(cost),
                    unit_cost_vnd_with_vat: money(with_vat(cost, vat)),
                }
            }),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PriceRangeResponse {
    pub min: Decimal,
    pub max: Decimal,
    pub avg: Decimal,
}

impl PriceRangeResponse {
    fn new(r: PriceRange, unit: &PriceUnit) -> Self {
        Self {
            min: money(unit.price(r.min)),
            max: money(unit.price(r.max)),
            avg: money(unit.price(r.avg)),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ItemPriceResponse {
    pub item: ItemRefResponse,
    pub unit: PriceUnitResponse,
    pub last: Option<PurchasePointResponse>,
    pub purchase_count: i64,
    pub purchased_qty: Decimal,
    pub price_vnd: Option<PriceRangeResponse>,
    pub price_vnd_with_vat: Option<PriceRangeResponse>,
    pub stock_qty: Decimal,
    pub stock_cost_vnd: Option<Decimal>,
    pub stock_cost_vnd_with_vat: Option<Decimal>,
    pub stock_value_vnd: Decimal,
    pub stock_value_vnd_with_vat: Decimal,
}

impl From<ItemPrice> for ItemPriceResponse {
    fn from(p: ItemPrice) -> Self {
        let unit = p.unit;
        let avg = p.stock.avg_cost_base();
        Self {
            unit: PriceUnitResponse::from(&unit),
            last: p.last.map(|l| PurchasePointResponse::new(l, &unit)),
            purchase_count: p.stats.as_ref().map_or(0, |s| s.count),
            purchased_qty: money(
                p.stats
                    .as_ref()
                    .map_or(Decimal::ZERO, |s| unit.qty(s.qty_base)),
            ),
            price_vnd: p
                .stats
                .as_ref()
                .map(|s| PriceRangeResponse::new(s.vnd, &unit)),
            price_vnd_with_vat: p
                .stats
                .as_ref()
                .map(|s| PriceRangeResponse::new(s.vnd_with_vat, &unit)),
            stock_qty: money(unit.qty(p.stock.qty_base)),
            stock_cost_vnd: avg.map(|(cost, _)| money(unit.price(cost))),
            stock_cost_vnd_with_vat: avg.map(|(_, cost)| money(unit.price(cost))),
            stock_value_vnd: money(p.stock.value_vnd),
            stock_value_vnd_with_vat: money(p.stock.value_vnd_with_vat),
            item: p.item.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ItemPriceHistoryResponse {
    pub item: ItemRefResponse,
    pub unit: PriceUnitResponse,
    pub entries: Vec<PurchasePointResponse>,
}

impl From<ItemPriceHistory> for ItemPriceHistoryResponse {
    fn from(h: ItemPriceHistory) -> Self {
        let unit = h.unit;
        Self {
            unit: PriceUnitResponse::from(&unit),
            entries: h
                .entries
                .into_iter()
                .map(|p| PurchasePointResponse::new(p, &unit))
                .collect(),
            item: h.item.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LastOrderPriceResponse {
    pub po_id: Uuid,
    pub po_number: String,
    pub order_date: NaiveDate,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub uom_code: String,
    pub conversion_factor: Decimal,
    pub unit_price: Decimal,
    pub unit_price_base: Decimal,
    pub vat_rate_pct: Decimal,
}

impl From<LastOrderPrice> for LastOrderPriceResponse {
    fn from(p: LastOrderPrice) -> Self {
        Self {
            po_id: p.po_id,
            po_number: p.po_number,
            order_date: p.order_date,
            currency: p.currency,
            exchange_rate: p.exchange_rate.normalize(),
            uom_code: p.uom_code,
            conversion_factor: p.conversion_factor.normalize(),
            unit_price: p.unit_price.normalize(),
            unit_price_base: p.unit_price_base.normalize(),
            vat_rate_pct: p.vat_rate_pct.normalize(),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use domain::entities::item_price::{PricedLot, StockValue};

    use super::*;

    fn kg() -> PriceUnit {
        PriceUnit {
            code: "KG".into(),
            name: "Kilôgam".into(),
            base_per_unit: Decimal::from(1000),
        }
    }

    fn point() -> PurchasePoint {
        PurchasePoint {
            gr_line_id: Uuid::nil(),
            gr_id: Uuid::nil(),
            gr_number: "GR2612-0001".into(),
            received_at: Utc.with_ymd_and_hms(2026, 12, 1, 3, 0, 0).unwrap(),
            purchase_order: None,
            vendor: None,
            seller_name: Some("Chợ".into()),
            currency: Currency::Usd,
            exchange_rate: Decimal::from(25_000),
            qty_base: Decimal::from(2500),
            price_base: Decimal::new(4, 3),
            vat_rate_pct: Decimal::from(10),
            lot: Some(PricedLot {
                id: Uuid::nil(),
                lot_code: "L1".into(),
                unit_cost_vnd: Decimal::from(110),
            }),
        }
    }

    #[test]
    fn purchase_point_is_priced_per_kg_with_and_without_vat() {
        let r = PurchasePointResponse::new(point(), &kg());
        assert_eq!(r.qty, Decimal::new(25, 1));
        assert_eq!(r.unit_price, Decimal::from(4));
        assert_eq!(r.unit_price_vnd, Decimal::from(100_000));
        assert_eq!(r.unit_price_vnd_with_vat, Decimal::from(110_000));
        let lot = r.lot.unwrap();
        assert_eq!(lot.unit_cost_vnd, Decimal::from(110_000));
        assert_eq!(lot.unit_cost_vnd_with_vat, Decimal::from(121_000));
    }

    #[test]
    fn item_without_purchases_still_shows_stock_cost() {
        let price = ItemPrice {
            item: domain::entities::item::ItemRef {
                id: Uuid::nil(),
                code: "NL1".into(),
                name: "Nguyên liệu".into(),
                item_type: ItemType::RawMaterial,
                base_uom_code: "G".into(),
                is_active: true,
            },
            unit: kg(),
            last: None,
            stats: None,
            stock: StockValue {
                qty_base: Decimal::from(500),
                value_vnd: Decimal::from(50_000),
                value_vnd_with_vat: Decimal::from(54_000),
            },
        };
        let r = ItemPriceResponse::from(price);
        assert_eq!(r.purchase_count, 0);
        assert!(r.price_vnd.is_none());
        assert_eq!(r.stock_qty, Decimal::new(5, 1));
        assert_eq!(r.stock_cost_vnd, Some(Decimal::from(100_000)));
        assert_eq!(r.stock_cost_vnd_with_vat, Some(Decimal::from(108_000)));
    }
}
