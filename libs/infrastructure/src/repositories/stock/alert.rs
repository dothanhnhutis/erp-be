//! Cảnh báo kho (chỉ đọc): lô sắp / đã hết hạn, lô đến ngày kiểm lại, hàng dưới tồn tối thiểu.
//!
//! - Chỉ lô còn tồn (> 0), tồn lọc theo kho nếu có `location_id`.
//! - Hạn dùng của lô tự sản xuất, không thì của lô NCC; hết hạn TỪ ngày đó; ngày theo giờ VN.
//! - Tồn thấp: phần đã giữ cho lệnh sản xuất không còn là tồn dùng được.
//! - Các hàm `pub(crate)` dùng chung cho API và cho thông báo cảnh báo hằng ngày.

use std::{collections::HashMap, sync::LazyLock};

use domain::{
    entities::{
        scheduled_job::vn_date,
        stock::{LotBalance, LotSummary},
        stock_alert::{
            AlertCounts, AlertDigest, AlertSettings, ExpiringLot, LowStockItem, RetestDueLot,
        },
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock_alert::{ExpiringFilter, LowStockFilter, RetestFilter, StockAlertRepo},
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgPool,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{
    BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols, TODAY_VN,
};
use crate::{persistence::error::map_sqlx_error, repositories::catalog::count};

/// Tồn còn > 0 theo lô, trong kho `$1` (NULL = mọi kho).
const STOCK_BY_LOT: &str = "stk AS ( \
     SELECT sbal.lot_id, sum(sbal.qty_base) AS qty_base \
     FROM stock_balances sbal \
     JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
     JOIN warehouse_zones z ON z.id = sb.zone_id \
     WHERE sbal.qty_base > 0 AND ($1::UUID IS NULL OR z.location_id = $1) \
     GROUP BY sbal.lot_id)";

/// `$2` ngưỡng theo tham số, `$3` mặc định, `$4` loại hàng, `$5` hàng, `$6` trạng thái lô,
/// `$7` chỉ đã hết hạn (TRUE) / chỉ chưa hết (FALSE) / cả hai (NULL).
static EXPIRING_FROM: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH {STOCK_BY_LOT}, \
         x AS ( \
             SELECT stk.lot_id, stk.qty_base, \
                    COALESCE(l.expiry_date, vl.expiry_date) - {TODAY_VN} AS days_left, \
                    COALESCE($2::INTEGER, i.expiry_warning_days, $3::INTEGER) AS warning_days \
             FROM stk JOIN lots l ON l.id = stk.lot_id \
             LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
             JOIN items i ON i.id = l.item_id \
             WHERE COALESCE(l.expiry_date, vl.expiry_date) IS NOT NULL \
               AND ($4::VARCHAR IS NULL OR i.item_type = $4) \
               AND ($5::UUID IS NULL OR l.item_id = $5) \
               AND ($6::VARCHAR IS NULL OR l.status = $6)) \
         SELECT {{COLUMNS}} FROM x \
         JOIN lots l ON l.id = x.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = l.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE x.days_left <= x.warning_days \
           AND ($7::BOOLEAN IS NULL OR (x.days_left <= 0) = $7)"
    )
});

static COUNT_EXPIRING: LazyLock<String> =
    LazyLock::new(|| EXPIRING_FROM.replace("{COLUMNS}", "count(*)"));

static SELECT_EXPIRING: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} ORDER BY COALESCE(l.expiry_date, vl.expiry_date), l.lot_code LIMIT $8 OFFSET $9",
        EXPIRING_FROM.replace(
            "{COLUMNS}",
            &format!(
                "{LOT_SUMMARY_COLUMNS}, {ITEM_COLUMNS}, x.qty_base, \
                 round(x.qty_base * l.unit_cost_vnd, 2) AS value_vnd, x.days_left, x.warning_days"
            ),
        )
    )
});

/// `$2` ngưỡng theo tham số, `$3` mặc định, `$4` loại hàng, `$5` hàng. Lô đã duyệt sắp / tới ngày
/// kiểm lại + lô đang chờ kiểm nghiệm lại (nhắc tới khi QC kết luận).
static RETEST_FROM: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH {STOCK_BY_LOT} \
         SELECT {{COLUMNS}} FROM stk \
         JOIN lots l ON l.id = stk.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = l.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE l.status IN ('RELEASED', 'RETEST') AND l.retest_date IS NOT NULL \
           AND l.retest_date - {TODAY_VN} <= COALESCE($2::INTEGER, $3::INTEGER) \
           AND ($4::VARCHAR IS NULL OR i.item_type = $4) \
           AND ($5::UUID IS NULL OR l.item_id = $5)"
    )
});

static COUNT_RETEST: LazyLock<String> =
    LazyLock::new(|| RETEST_FROM.replace("{COLUMNS}", "count(*)"));

static SELECT_RETEST: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} ORDER BY l.retest_date, l.lot_code LIMIT $6 OFFSET $7",
        RETEST_FROM.replace(
            "{COLUMNS}",
            &format!(
                "{LOT_SUMMARY_COLUMNS}, {ITEM_COLUMNS}, l.retest_date, \
                 l.retest_date - {TODAY_VN} AS days_left, stk.qty_base, \
                 round(stk.qty_base * l.unit_cost_vnd, 2) AS value_vnd"
            ),
        )
    )
});

/// `$1` kho (chỉ lọc tồn), `$2` loại hàng. Tồn dùng được: lô đã duyệt / chờ QC (cả chờ kiểm
/// nghiệm lại) còn hạn. PO đang
/// về: dòng của PO đã xác nhận / nhận một phần, phần chưa nhận.
static LOW_STOCK_FROM: LazyLock<String> = LazyLock::new(|| {
    format!(
        "WITH stk AS ( \
             SELECT l.item_id, \
                    sum(sbal.qty_base - sbal.reserved_qty_base) \
                        FILTER (WHERE l.status = 'RELEASED') AS released_qty, \
                    sum(sbal.qty_base) FILTER (WHERE l.status IN ('QUARANTINE', 'RETEST')) \
                        AS quarantine_qty \
             FROM stock_balances sbal \
             JOIN lots l ON l.id = sbal.lot_id \
             LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
             JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
             JOIN warehouse_zones z ON z.id = sb.zone_id \
             WHERE sbal.qty_base > 0 \
               AND NOT COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= {TODAY_VN}, FALSE) \
               AND ($1::UUID IS NULL OR z.location_id = $1) \
             GROUP BY l.item_id), \
         po AS ( \
             SELECT pl.item_id, \
                    sum(GREATEST(pl.ordered_qty_base - pl.received_qty, 0)) AS qty \
             FROM purchase_order_lines pl JOIN purchase_orders p ON p.id = pl.po_id \
             WHERE p.status IN ('CONFIRMED', 'PARTIALLY_RECEIVED') \
             GROUP BY pl.item_id), \
         x AS ( \
             SELECT i.id, COALESCE(stk.released_qty, 0) AS released_qty, \
                    COALESCE(stk.quarantine_qty, 0) AS quarantine_qty, \
                    COALESCE(po.qty, 0) AS on_order_qty \
             FROM items i \
             LEFT JOIN stk ON stk.item_id = i.id \
             LEFT JOIN po ON po.item_id = i.id \
             WHERE i.is_active AND i.is_stock_tracked AND i.min_stock_qty_base IS NOT NULL \
               AND ($2::VARCHAR IS NULL OR i.item_type = $2)) \
         SELECT {{COLUMNS}} FROM x \
         JOIN items i ON i.id = x.id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE x.released_qty + x.quarantine_qty + x.on_order_qty < i.min_stock_qty_base"
    )
});

static COUNT_LOW_STOCK: LazyLock<String> =
    LazyLock::new(|| LOW_STOCK_FROM.replace("{COLUMNS}", "count(*)"));

static SELECT_LOW_STOCK: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} ORDER BY i.code LIMIT $3 OFFSET $4",
        LOW_STOCK_FROM.replace(
            "{COLUMNS}",
            &format!(
                "{ITEM_COLUMNS}, i.min_stock_qty_base, i.reorder_qty_base, x.released_qty, \
                 x.quarantine_qty, x.on_order_qty"
            ),
        )
    )
});

/// Tồn theo vị trí của các lô `$1`, trong kho `$2` (NULL = mọi kho).
static SELECT_BALANCES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT sbal.lot_id, sbal.qty_base, round(sbal.qty_base * l.unit_cost_vnd, 2) AS value_vnd, \
         sbal.updated_at, {BIN_COLUMNS} \
         FROM stock_balances sbal \
         JOIN lots l ON l.id = sbal.lot_id \
         JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE sbal.lot_id = ANY($1) AND sbal.qty_base > 0 \
           AND ($2::UUID IS NULL OR lo.id = $2) \
         ORDER BY lo.code, z.code, sb.code"
    )
});

#[derive(sqlx::FromRow)]
struct ExpiringRow {
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
    qty_base: Decimal,
    value_vnd: Decimal,
    days_left: i32,
    warning_days: i32,
}

#[derive(sqlx::FromRow)]
struct RetestRow {
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
    retest_date: NaiveDate,
    days_left: i32,
    qty_base: Decimal,
    value_vnd: Decimal,
}

#[derive(sqlx::FromRow)]
struct LowStockRow {
    #[sqlx(flatten)]
    item: ItemCols,
    min_stock_qty_base: Decimal,
    reorder_qty_base: Option<Decimal>,
    released_qty: Decimal,
    quarantine_qty: Decimal,
    on_order_qty: Decimal,
}

impl TryFrom<LowStockRow> for LowStockItem {
    type Error = DomainError;
    fn try_from(r: LowStockRow) -> Result<Self, Self::Error> {
        Ok(LowStockItem {
            item: r.item.try_into()?,
            min_stock_qty_base: r.min_stock_qty_base,
            reorder_qty_base: r.reorder_qty_base,
            released_qty_base: r.released_qty,
            quarantine_qty_base: r.quarantine_qty,
            on_order_qty_base: r.on_order_qty,
        })
    }
}

#[derive(sqlx::FromRow)]
struct BalanceRow {
    lot_id: Uuid,
    qty_base: Decimal,
    value_vnd: Decimal,
    updated_at: DateTime<Utc>,
    #[sqlx(flatten)]
    bin: BinCols,
}

/// Tồn theo vị trí, gom theo lô.
async fn balances(
    pool: &PgPool,
    lot_ids: &[Uuid],
    location_id: Option<Uuid>,
) -> Result<HashMap<Uuid, Vec<LotBalance>>, RepoError> {
    if lot_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<BalanceRow> = sqlx::query_as(SELECT_BALANCES.as_str())
        .bind(lot_ids)
        .bind(location_id)
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    let mut by_lot: HashMap<Uuid, Vec<LotBalance>> = HashMap::new();
    for r in rows {
        by_lot.entry(r.lot_id).or_default().push(LotBalance {
            bin: r.bin.try_into()?,
            qty_base: r.qty_base,
            value_vnd: r.value_vnd,
            updated_at: r.updated_at,
        });
    }
    Ok(by_lot)
}

pub(crate) async fn expiring(
    pool: &PgPool,
    filter: &ExpiringFilter,
    settings: AlertSettings,
    page: PageRequest,
) -> Result<Paged<ExpiringLot>, RepoError> {
    let item_type = filter.item_type.map(|t| t.as_str());
    let status = filter.status.map(|s| s.as_str());
    let total: i64 = sqlx::query_scalar(COUNT_EXPIRING.as_str())
        .bind(filter.location_id)
        .bind(filter.within_days)
        .bind(settings.expiry_warning_days)
        .bind(item_type)
        .bind(filter.item_id)
        .bind(status)
        .bind(filter.expired)
        .fetch_one(pool)
        .await
        .map_err(map_sqlx_error)?;
    let rows: Vec<ExpiringRow> = sqlx::query_as(SELECT_EXPIRING.as_str())
        .bind(filter.location_id)
        .bind(filter.within_days)
        .bind(settings.expiry_warning_days)
        .bind(item_type)
        .bind(filter.item_id)
        .bind(status)
        .bind(filter.expired)
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;

    let lots = rows
        .into_iter()
        .map(|r| {
            Ok((
                LotSummary::try_from(r.lot)?,
                r.item.try_into()?,
                (r.qty_base, r.value_vnd, r.days_left, r.warning_days),
            ))
        })
        .collect::<Result<Vec<_>, DomainError>>()?;
    let ids: Vec<Uuid> = lots.iter().map(|(lot, ..)| lot.id).collect();
    let mut by_lot = balances(pool, &ids, filter.location_id).await?;
    Ok(Paged {
        items: lots
            .into_iter()
            .map(
                |(lot, item, (qty_base, value_vnd, days_left, warning_days))| ExpiringLot {
                    balances: by_lot.remove(&lot.id).unwrap_or_default(),
                    item,
                    lot,
                    days_left,
                    warning_days,
                    qty_base,
                    value_vnd,
                },
            )
            .collect(),
        total: count(total),
    })
}

pub(crate) async fn retest_due(
    pool: &PgPool,
    filter: &RetestFilter,
    settings: AlertSettings,
    page: PageRequest,
) -> Result<Paged<RetestDueLot>, RepoError> {
    let item_type = filter.item_type.map(|t| t.as_str());
    let total: i64 = sqlx::query_scalar(COUNT_RETEST.as_str())
        .bind(filter.location_id)
        .bind(filter.within_days)
        .bind(settings.retest_warning_days)
        .bind(item_type)
        .bind(filter.item_id)
        .fetch_one(pool)
        .await
        .map_err(map_sqlx_error)?;
    let rows: Vec<RetestRow> = sqlx::query_as(SELECT_RETEST.as_str())
        .bind(filter.location_id)
        .bind(filter.within_days)
        .bind(settings.retest_warning_days)
        .bind(item_type)
        .bind(filter.item_id)
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;

    let lots = rows
        .into_iter()
        .map(|r| {
            Ok((
                LotSummary::try_from(r.lot)?,
                r.item.try_into()?,
                (r.retest_date, r.days_left, r.qty_base, r.value_vnd),
            ))
        })
        .collect::<Result<Vec<_>, DomainError>>()?;
    let ids: Vec<Uuid> = lots.iter().map(|(lot, ..)| lot.id).collect();
    let mut by_lot = balances(pool, &ids, filter.location_id).await?;
    Ok(Paged {
        items: lots
            .into_iter()
            .map(
                |(lot, item, (retest_date, days_left, qty_base, value_vnd))| RetestDueLot {
                    balances: by_lot.remove(&lot.id).unwrap_or_default(),
                    item,
                    lot,
                    retest_date,
                    days_left,
                    qty_base,
                    value_vnd,
                },
            )
            .collect(),
        total: count(total),
    })
}

pub(crate) async fn low_stock(
    pool: &PgPool,
    filter: &LowStockFilter,
    page: PageRequest,
) -> Result<Paged<LowStockItem>, RepoError> {
    let item_type = filter.item_type.map(|t| t.as_str());
    let total: i64 = sqlx::query_scalar(COUNT_LOW_STOCK.as_str())
        .bind(filter.location_id)
        .bind(item_type)
        .fetch_one(pool)
        .await
        .map_err(map_sqlx_error)?;
    let rows: Vec<LowStockRow> = sqlx::query_as(SELECT_LOW_STOCK.as_str())
        .bind(filter.location_id)
        .bind(item_type)
        .bind(page.limit())
        .bind(page.offset())
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Paged {
        items: rows
            .into_iter()
            .map(LowStockItem::try_from)
            .collect::<Result<_, _>>()?,
        total: count(total),
    })
}

fn only_expired(expired: bool) -> ExpiringFilter {
    ExpiringFilter {
        expired: Some(expired),
        ..Default::default()
    }
}

pub(crate) async fn counts(
    pool: &PgPool,
    settings: AlertSettings,
) -> Result<AlertCounts, RepoError> {
    let one = PageRequest {
        page: 1,
        page_size: 1,
    };
    Ok(AlertCounts {
        expired: expiring(pool, &only_expired(true), settings, one)
            .await?
            .total,
        expiring: expiring(pool, &only_expired(false), settings, one)
            .await?
            .total,
        retest_due: retest_due(pool, &RetestFilter::default(), settings, one)
            .await?
            .total,
        low_stock: low_stock(pool, &LowStockFilter::default(), one)
            .await?
            .total,
    })
}

/// Dữ kiện thông báo cảnh báo hằng ngày: số đếm + tối đa `per_group` dòng đầu mỗi nhóm. `None`
/// nếu không có cảnh báo nào.
pub(crate) async fn digest(
    pool: &PgPool,
    settings: AlertSettings,
    per_group: u32,
) -> Result<Option<AlertDigest>, RepoError> {
    let first = PageRequest {
        page: 1,
        page_size: per_group,
    };
    let expired = expiring(pool, &only_expired(true), settings, first).await?;
    let soon = expiring(pool, &only_expired(false), settings, first).await?;
    let retest = retest_due(pool, &RetestFilter::default(), settings, first).await?;
    let low = low_stock(pool, &LowStockFilter::default(), first).await?;
    let counts = AlertCounts {
        expired: expired.total,
        expiring: soon.total,
        retest_due: retest.total,
        low_stock: low.total,
    };
    if counts.is_empty() {
        return Ok(None);
    }
    Ok(Some(AlertDigest {
        date: vn_date(Utc::now()),
        counts,
        expired: expired.items,
        expiring: soon.items,
        retest_due: retest.items,
        low_stock: low.items,
    }))
}

#[derive(Clone)]
pub struct PgStockAlertRepo {
    pool: PgPool,
}

impl PgStockAlertRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl StockAlertRepo for PgStockAlertRepo {
    async fn expiring(
        &self,
        filter: &ExpiringFilter,
        settings: AlertSettings,
        page: PageRequest,
    ) -> Result<Paged<ExpiringLot>, RepoError> {
        expiring(&self.pool, filter, settings, page).await
    }

    async fn retest_due(
        &self,
        filter: &RetestFilter,
        settings: AlertSettings,
        page: PageRequest,
    ) -> Result<Paged<RetestDueLot>, RepoError> {
        retest_due(&self.pool, filter, settings, page).await
    }

    async fn low_stock(
        &self,
        filter: &LowStockFilter,
        page: PageRequest,
    ) -> Result<Paged<LowStockItem>, RepoError> {
        low_stock(&self.pool, filter, page).await
    }

    async fn counts(&self, settings: AlertSettings) -> Result<AlertCounts, RepoError> {
        counts(&self.pool, settings).await
    }
}
