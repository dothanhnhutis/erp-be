use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        currency::Currency,
        item::ItemRef,
        item_price::{
            ItemPrice, ItemPriceHistory, LastOrderPrice, PRICE_UNITS, PriceRange, PriceUnit,
            PricedLot, PurchaseOrderRef, PurchasePoint, PurchaseStats, StockValue,
        },
        vendor::VendorRef,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        item_price::{ItemPriceFilter, ItemPriceRepo, ItemPriceSort, PriceHistoryFilter},
    },
};
use rust_decimal::Decimal;
use sqlx::{
    AssertSqlSafe, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::item_ref;
use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, order_by, push_contains_any},
    repositories::catalog::count,
};

pub(crate) static PRICE_UNIT_JOIN: LazyLock<String> = LazyLock::new(|| {
    let mut case = String::from("CASE bu.dimension");
    for (dimension, code) in PRICE_UNITS {
        case.push_str(&format!(" WHEN '{dimension}' THEN '{code}'"));
    }
    case.push_str(" END");
    format!(
        " LEFT JOIN LATERAL (SELECT u.code, u.name, u.ratio_to_anchor / bu.ratio_to_anchor AS base_per_unit \
         FROM uoms u WHERE u.dimension = bu.dimension AND u.ratio_to_anchor IS NOT NULL \
         AND bu.ratio_to_anchor IS NOT NULL AND u.code = {case}) pu ON TRUE"
    )
});

pub(crate) const POINTS: &str = "pts AS ( \
    SELECT gl.id AS gr_line_id, gl.item_id, g.id AS gr_id, g.gr_number, g.received_at, \
           po.id AS po_id, po.po_number, v.id AS vendor_id, v.code AS vendor_code, \
           v.name AS vendor_name, v.is_active AS vendor_is_active, g.seller_name, g.currency, \
           COALESCE(inv.exchange_rate, gl.exchange_rate) AS exchange_rate, \
           gl.received_qty_base AS qty_base, \
           COALESCE(inv.price_base, gl.unit_cost / gl.conversion_factor) AS price_base, \
           COALESCE((SELECT vil.vat_rate_pct FROM vendor_invoice_lines vil \
                     JOIN vendor_invoices vi ON vi.id = vil.invoice_id \
                     WHERE vil.gr_line_id = gl.id AND vi.status = 'POSTED' \
                     ORDER BY vi.invoice_date DESC, vi.invoice_number DESC LIMIT 1), \
                    pl.vat_rate_pct, 0) AS vat_rate_pct, \
           l.id AS lot_id, l.lot_code, l.unit_cost_vnd AS lot_unit_cost_vnd \
    FROM goods_receipt_lines gl \
    JOIN goods_receipts g ON g.id = gl.gr_id \
    LEFT JOIN purchase_order_lines pl ON pl.id = gl.po_line_id \
    LEFT JOIN purchase_orders po ON po.id = pl.po_id \
    LEFT JOIN vendors v ON v.id = g.vendor_id \
    LEFT JOIN lots l ON l.id = gl.lot_id \
    LEFT JOIN LATERAL (SELECT sum(vil.qty * vil.unit_price) / sum(vil.qty_base) AS price_base, \
             round(sum(vil.qty * vil.unit_price * vi.exchange_rate) \
               / NULLIF(sum(vil.qty * vil.unit_price), 0), 6) AS exchange_rate \
           FROM vendor_invoice_lines vil JOIN vendor_invoices vi ON vi.id = vil.invoice_id \
           WHERE vil.gr_line_id = gl.id AND vi.status = 'POSTED') inv ON TRUE \
    WHERE g.status = 'POSTED' AND gl.received_qty_base > 0)";

const POINT_COLUMNS: &str = "p.gr_line_id, p.gr_id, p.gr_number, p.received_at, p.po_id, \
    p.po_number, p.vendor_id, p.vendor_code, p.vendor_name, p.vendor_is_active, p.seller_name, \
    p.currency, p.exchange_rate, p.qty_base, p.price_base, p.vat_rate_pct, p.lot_id, p.lot_code, \
    p.lot_unit_cost_vnd";

const RECEIVED_DATE: &str = "(p.received_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE";

const LIST_COLUMNS: &str = " SELECT i.id AS item_id, i.code AS item_code, i.display_name AS item_name, \
    i.item_type, i.is_active AS item_is_active, bu.code AS base_uom_code, bu.name AS base_uom_name, \
    pu.code AS unit_code, pu.name AS unit_name, pu.base_per_unit, \
    lp.gr_line_id, lp.gr_id, lp.gr_number, lp.received_at, lp.po_id, lp.po_number, lp.vendor_id, \
    lp.vendor_code, lp.vendor_name, lp.vendor_is_active, lp.seller_name, lp.currency, \
    lp.exchange_rate, lp.qty_base, lp.price_base, lp.vat_rate_pct, lp.lot_id, lp.lot_code, \
    lp.lot_unit_cost_vnd, \
    ps.cnt AS purchase_count, ps.qty AS purchased_qty_base, ps.min_vnd, ps.max_vnd, ps.avg_vnd, \
    ps.min_vat, ps.max_vat, ps.avg_vat, \
    st.stock_qty_base, st.stock_value_vnd, st.stock_value_vnd_vat";

fn push_with(
    qb: &mut QueryBuilder<Postgres>,
    vendor_id: Option<Uuid>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) {
    qb.push("WITH ")
        .push(POINTS)
        .push(", fp AS (SELECT * FROM pts p WHERE TRUE");
    if let Some(vendor_id) = vendor_id {
        qb.push(" AND p.vendor_id = ").push_bind(vendor_id);
    }
    if let Some(from) = from {
        qb.push(" AND ")
            .push(RECEIVED_DATE)
            .push(" >= ")
            .push_bind(from);
    }
    if let Some(to) = to {
        qb.push(" AND ")
            .push(RECEIVED_DATE)
            .push(" <= ")
            .push_bind(to);
    }
    qb.push(")");
}

fn push_from(qb: &mut QueryBuilder<Postgres>, f: &ItemPriceFilter) {
    qb.push(
        " FROM items i JOIN uoms bu ON bu.id = i.base_uom_id",
    )
    .push(PRICE_UNIT_JOIN.as_str())
    .push(
        " LEFT JOIN LATERAL (SELECT * FROM fp p WHERE p.item_id = i.id \
         ORDER BY p.received_at DESC, p.gr_number DESC, p.gr_line_id DESC LIMIT 1) lp ON TRUE \
         LEFT JOIN LATERAL (SELECT count(*) AS cnt, sum(p.qty_base) AS qty, \
           min(p.price_base * p.exchange_rate) AS min_vnd, \
           max(p.price_base * p.exchange_rate) AS max_vnd, \
           sum(p.qty_base * p.price_base * p.exchange_rate) / NULLIF(sum(p.qty_base), 0) AS avg_vnd, \
           min(p.price_base * p.exchange_rate * (100 + p.vat_rate_pct) / 100) AS min_vat, \
           max(p.price_base * p.exchange_rate * (100 + p.vat_rate_pct) / 100) AS max_vat, \
           sum(p.qty_base * p.price_base * p.exchange_rate * (100 + p.vat_rate_pct) / 100) \
             / NULLIF(sum(p.qty_base), 0) AS avg_vat \
           FROM fp p WHERE p.item_id = i.id) ps ON TRUE \
         LEFT JOIN LATERAL (SELECT COALESCE(sum(sb.qty_base), 0) AS stock_qty_base, \
           COALESCE(sum(sb.qty_base * sl.unit_cost_vnd), 0) AS stock_value_vnd, \
           COALESCE(sum(sb.qty_base * sl.unit_cost_vnd \
             * (100 + COALESCE((SELECT p.vat_rate_pct FROM pts p WHERE p.lot_id = sl.id \
                                ORDER BY p.received_at LIMIT 1), 0)) / 100), 0) \
             AS stock_value_vnd_vat \
           FROM stock_balances sb JOIN lots sl ON sl.id = sb.lot_id \
           WHERE sb.item_id = i.id AND sb.qty_base > 0) st ON TRUE",
    );
    let mut cond = Where::default();
    if !f.include_inactive {
        cond.next(qb).push("i.is_active");
    }
    if let Some(t) = f.item_type {
        cond.next(qb).push("i.item_type = ").push_bind(t.as_str());
    }
    if f.priced_only || f.vendor_id.is_some() {
        cond.next(qb).push("ps.cnt > 0");
    }
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["i.code", "i.name", "i.alias"], q);
    }
}

#[derive(sqlx::FromRow)]
struct PointCols {
    gr_line_id: Option<Uuid>,
    gr_id: Option<Uuid>,
    gr_number: Option<String>,
    received_at: Option<DateTime<Utc>>,
    po_id: Option<Uuid>,
    po_number: Option<String>,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    seller_name: Option<String>,
    currency: Option<String>,
    exchange_rate: Option<Decimal>,
    qty_base: Option<Decimal>,
    price_base: Option<Decimal>,
    vat_rate_pct: Option<Decimal>,
    lot_id: Option<Uuid>,
    lot_code: Option<String>,
    lot_unit_cost_vnd: Option<Decimal>,
}

impl PointCols {
    fn into_point(self) -> Result<Option<PurchasePoint>, DomainError> {
        let (
            Some(gr_line_id),
            Some(gr_id),
            Some(gr_number),
            Some(received_at),
            Some(currency),
            Some(exchange_rate),
            Some(qty_base),
            Some(price_base),
            Some(vat_rate_pct),
        ) = (
            self.gr_line_id,
            self.gr_id,
            self.gr_number,
            self.received_at,
            self.currency,
            self.exchange_rate,
            self.qty_base,
            self.price_base,
            self.vat_rate_pct,
        )
        else {
            return Ok(None);
        };
        let purchase_order = match (self.po_id, self.po_number) {
            (Some(id), Some(po_number)) => Some(PurchaseOrderRef { id, po_number }),
            _ => None,
        };
        let vendor = match (
            self.vendor_id,
            self.vendor_code,
            self.vendor_name,
            self.vendor_is_active,
        ) {
            (Some(id), Some(code), Some(name), Some(is_active)) => Some(VendorRef {
                id,
                code,
                name,
                is_active,
            }),
            _ => None,
        };
        let lot = match (self.lot_id, self.lot_code, self.lot_unit_cost_vnd) {
            (Some(id), Some(lot_code), Some(unit_cost_vnd)) => Some(PricedLot {
                id,
                lot_code,
                unit_cost_vnd,
            }),
            _ => None,
        };
        Ok(Some(PurchasePoint {
            gr_line_id,
            gr_id,
            gr_number,
            received_at,
            purchase_order,
            vendor,
            seller_name: self.seller_name,
            currency: Currency::from_str(&currency)?,
            exchange_rate,
            qty_base,
            price_base,
            vat_rate_pct,
            lot,
        }))
    }
}

#[derive(sqlx::FromRow)]
struct UnitCols {
    item_id: Uuid,
    item_code: String,
    item_name: String,
    item_type: String,
    item_is_active: bool,
    base_uom_code: String,
    base_uom_name: String,
    unit_code: Option<String>,
    unit_name: Option<String>,
    base_per_unit: Option<Decimal>,
}

impl UnitCols {
    fn split(self) -> Result<(ItemRef, PriceUnit), DomainError> {
        let unit = match (self.unit_code, self.unit_name, self.base_per_unit) {
            (Some(code), Some(name), Some(base_per_unit)) => PriceUnit {
                code,
                name,
                base_per_unit,
            },
            _ => PriceUnit {
                code: self.base_uom_code.clone(),
                name: self.base_uom_name,
                base_per_unit: Decimal::ONE,
            },
        };
        let item = item_ref(
            self.item_id,
            self.item_code,
            self.item_name,
            &self.item_type,
            self.base_uom_code,
            self.item_is_active,
        )?;
        Ok((item, unit))
    }
}

#[derive(sqlx::FromRow)]
struct ListRow {
    #[sqlx(flatten)]
    unit: UnitCols,
    #[sqlx(flatten)]
    last: PointCols,
    purchase_count: i64,
    purchased_qty_base: Option<Decimal>,
    min_vnd: Option<Decimal>,
    max_vnd: Option<Decimal>,
    avg_vnd: Option<Decimal>,
    min_vat: Option<Decimal>,
    max_vat: Option<Decimal>,
    avg_vat: Option<Decimal>,
    stock_qty_base: Decimal,
    stock_value_vnd: Decimal,
    stock_value_vnd_vat: Decimal,
}

impl TryFrom<ListRow> for ItemPrice {
    type Error = DomainError;
    fn try_from(r: ListRow) -> Result<Self, Self::Error> {
        let (item, unit) = r.unit.split()?;
        let stats = match (
            r.purchased_qty_base,
            r.min_vnd,
            r.max_vnd,
            r.avg_vnd,
            r.min_vat,
            r.max_vat,
            r.avg_vat,
        ) {
            (
                Some(qty_base),
                Some(min),
                Some(max),
                Some(avg),
                Some(min_vat),
                Some(max_vat),
                Some(avg_vat),
            ) if r.purchase_count > 0 => Some(PurchaseStats {
                count: r.purchase_count,
                qty_base,
                vnd: PriceRange { min, max, avg },
                vnd_with_vat: PriceRange {
                    min: min_vat,
                    max: max_vat,
                    avg: avg_vat,
                },
            }),
            _ => None,
        };
        Ok(ItemPrice {
            item,
            unit,
            last: r.last.into_point()?,
            stats,
            stock: StockValue {
                qty_base: r.stock_qty_base,
                value_vnd: r.stock_value_vnd,
                value_vnd_with_vat: r.stock_value_vnd_vat,
            },
        })
    }
}

const UNIT_OF_ITEM: &str = "SELECT i.id AS item_id, i.code AS item_code, i.display_name AS item_name, \
    i.item_type, i.is_active AS item_is_active, bu.code AS base_uom_code, bu.name AS base_uom_name, \
    pu.code AS unit_code, pu.name AS unit_name, pu.base_per_unit \
    FROM items i JOIN uoms bu ON bu.id = i.base_uom_id";

const LAST_ORDER_PRICE: &str = "SELECT po.id, po.po_number, po.order_date, po.currency, \
    po.exchange_rate, pl.uom_code, pl.conversion_factor, pl.unit_price, pl.unit_price_base, \
    pl.vat_rate_pct \
    FROM purchase_order_lines pl JOIN purchase_orders po ON po.id = pl.po_id \
    WHERE pl.item_id = $1 AND po.vendor_id = $2 AND po.status NOT IN ('DRAFT', 'CANCELLED') \
    ORDER BY po.order_date DESC, po.po_number DESC, pl.line_no LIMIT 1";

#[derive(Clone)]
pub struct PgItemPriceRepo {
    pool: PgPool,
}

impl PgItemPriceRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl ItemPriceRepo for PgItemPriceRepo {
    async fn list(
        &self,
        filter: &ItemPriceFilter,
        page: PageRequest,
    ) -> Result<Paged<ItemPrice>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("");
        push_with(
            &mut total,
            filter.vendor_id,
            filter.date_from,
            filter.date_to,
        );
        total.push(" SELECT count(*)");
        push_from(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new("");
        push_with(
            &mut rows,
            filter.vendor_id,
            filter.date_from,
            filter.date_to,
        );
        rows.push(LIST_COLUMNS);
        push_from(&mut rows, filter);
        rows.push(order_by(
            &filter.sort,
            |sort| match sort {
                ItemPriceSort::ItemCode => ("i.code", ""),
                ItemPriceSort::ItemName => ("lower(i.display_name)", ""),
                ItemPriceSort::LastPurchasedAt => ("lp.received_at", " NULLS LAST"),
                ItemPriceSort::LastPrice => ("lp.price_base * lp.exchange_rate", " NULLS LAST"),
                ItemPriceSort::StockQty => ("st.stock_qty_base", ""),
            },
            "i.id",
        ))
        .push(" LIMIT ")
        .push_bind(page.limit())
        .push(" OFFSET ")
        .push_bind(page.offset());
        let items: Vec<ListRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(ItemPrice::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn history(
        &self,
        item_id: Uuid,
        filter: &PriceHistoryFilter,
    ) -> Result<Option<ItemPriceHistory>, RepoError> {
        let sql = format!("{UNIT_OF_ITEM}{} WHERE i.id = $1", PRICE_UNIT_JOIN.as_str());
        let unit: Option<UnitCols> = sqlx::query_as(AssertSqlSafe(sql))
            .bind(item_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let Some(unit) = unit else {
            return Ok(None);
        };
        let (item, unit) = unit.split()?;

        let mut qb = QueryBuilder::<Postgres>::new("");
        push_with(&mut qb, filter.vendor_id, filter.date_from, filter.date_to);
        qb.push(" SELECT ")
            .push(POINT_COLUMNS)
            .push(" FROM fp p WHERE p.item_id = ")
            .push_bind(item_id)
            .push(" ORDER BY p.received_at DESC, p.gr_number DESC, p.gr_line_id DESC");
        let rows: Vec<PointCols> = qb
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let entries = rows
            .into_iter()
            .filter_map(|r| r.into_point().transpose())
            .collect::<Result<_, _>>()?;
        Ok(Some(ItemPriceHistory {
            item,
            unit,
            entries,
        }))
    }

    async fn last_order_price(
        &self,
        item_id: Uuid,
        vendor_id: Uuid,
    ) -> Result<Option<LastOrderPrice>, RepoError> {
        type Row = (
            Uuid,
            String,
            NaiveDate,
            String,
            Decimal,
            String,
            Decimal,
            Decimal,
            Decimal,
            Decimal,
        );
        let row: Option<Row> = sqlx::query_as(LAST_ORDER_PRICE)
            .bind(item_id)
            .bind(vendor_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        row.map(
            |(
                po_id,
                po_number,
                order_date,
                currency,
                exchange_rate,
                uom_code,
                conversion_factor,
                unit_price,
                unit_price_base,
                vat_rate_pct,
            )| {
                Ok(LastOrderPrice {
                    po_id,
                    po_number,
                    order_date,
                    currency: Currency::from_str(&currency)?,
                    exchange_rate,
                    uom_code,
                    conversion_factor,
                    unit_price,
                    unit_price_base,
                    vat_rate_pct,
                })
            },
        )
        .transpose()
        .map_err(|e: DomainError| RepoError::from(e))
    }
}
