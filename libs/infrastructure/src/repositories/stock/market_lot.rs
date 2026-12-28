use std::sync::LazyLock;

use domain::{
    entities::lot_trace::{MarketLotDetail, MarketLotSummary, TraceDirection, TraceLimits},
    pagination::{PageRequest, Paged},
    repositories::{RepoError, stock::MarketLotFilter},
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{chrono::NaiveDate, uuid::Uuid},
};

use super::{ITEM_COLUMNS, ItemCols, trace};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, push_contains_any},
    repositories::catalog::count,
};

const MARKET_LOT_FROM: &str = "FROM lots l \
     JOIN items i ON i.id = l.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id";

static SELECT_SUMMARIES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT l.market_lot_code, {ITEM_COLUMNS}, count(*) AS batch_count, \
         COALESCE(sum(p.qty_base), 0) AS produced_qty_base, \
         COALESCE(sum(s.qty_base), 0) AS on_hand_qty_base, \
         COALESCE(sum(d.qty_base), 0) - COALESCE(sum(r.qty_base), 0) AS sold_qty_base, \
         min(l.mfg_date) AS first_mfg_date, max(l.mfg_date) AS last_mfg_date \
         {MARKET_LOT_FROM} \
         LEFT JOIN LATERAL (SELECT sum(m.qty_base) AS qty_base FROM inventory_movements m \
                            WHERE m.lot_id = l.id AND m.movement_type = 'PRODUCTION_IN') p ON TRUE \
         LEFT JOIN LATERAL (SELECT sum(x.qty_base) AS qty_base FROM stock_balances x \
                            WHERE x.lot_id = l.id) s ON TRUE \
         LEFT JOIN LATERAL (SELECT -sum(m.qty_base) AS qty_base FROM inventory_movements m \
                            JOIN stock_issue_lines sil ON sil.id = m.issue_line_id \
                            JOIN stock_issues gi ON gi.id = sil.issue_id \
                            WHERE m.lot_id = l.id AND gi.issue_type = 'SALE') d ON TRUE \
         LEFT JOIN LATERAL (SELECT sum(m.qty_base) AS qty_base FROM inventory_movements m \
                            WHERE m.lot_id = l.id AND m.movement_type = 'CUSTOMER_RETURN') r \
              ON TRUE"
    )
});

const GROUP_BY: &str = " GROUP BY l.market_lot_code, i.id, bu.code";
const ORDER_BY: &str = " ORDER BY max(l.mfg_date) DESC NULLS LAST, l.market_lot_code DESC, i.code";

#[derive(sqlx::FromRow)]
struct SummaryRow {
    market_lot_code: String,
    #[sqlx(flatten)]
    item: ItemCols,
    batch_count: i64,
    produced_qty_base: Decimal,
    on_hand_qty_base: Decimal,
    sold_qty_base: Decimal,
    first_mfg_date: Option<NaiveDate>,
    last_mfg_date: Option<NaiveDate>,
}

impl TryFrom<SummaryRow> for MarketLotSummary {
    type Error = RepoError;
    fn try_from(r: SummaryRow) -> Result<Self, Self::Error> {
        Ok(Self {
            market_lot_code: r.market_lot_code,
            item: r.item.try_into()?,
            batch_count: r.batch_count,
            produced_qty_base: r.produced_qty_base.normalize(),
            on_hand_qty_base: r.on_hand_qty_base.normalize(),
            sold_qty_base: r.sold_qty_base.normalize(),
            first_mfg_date: r.first_mfg_date,
            last_mfg_date: r.last_mfg_date,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &MarketLotFilter) {
    let mut cond = Where::default();
    cond.next(qb).push("l.market_lot_code IS NOT NULL");
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["l.market_lot_code", "i.code", "i.name", "i.alias"],
            q,
        );
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("l.item_id = ").push_bind(item_id);
    }
    if let Some(from) = f.from {
        cond.next(qb).push("l.mfg_date >= ").push_bind(from);
    }
    if let Some(to) = f.to {
        cond.next(qb).push("l.mfg_date <= ").push_bind(to);
    }
}

pub(crate) async fn list(
    pool: &PgPool,
    filter: &MarketLotFilter,
    page: PageRequest,
) -> Result<Paged<MarketLotSummary>, RepoError> {
    let mut total =
        QueryBuilder::<Postgres>::new(format!("SELECT count(*) FROM (SELECT 1 {MARKET_LOT_FROM}"));
    push_filters(&mut total, filter);
    total.push(GROUP_BY).push(") t");
    let total: i64 = total
        .build_query_scalar()
        .fetch_one(pool)
        .await
        .map_err(map_sqlx_error)?;

    let mut rows = QueryBuilder::<Postgres>::new(SELECT_SUMMARIES.as_str());
    push_filters(&mut rows, filter);
    rows.push(GROUP_BY)
        .push(ORDER_BY)
        .push(" LIMIT ")
        .push_bind(page.limit())
        .push(" OFFSET ")
        .push_bind(page.offset());
    let items: Vec<SummaryRow> = rows
        .build_query_as()
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Paged {
        items: items
            .into_iter()
            .map(MarketLotSummary::try_from)
            .collect::<Result<_, _>>()?,
        total: count(total),
    })
}

async fn summaries(
    conn: &mut PgConnection,
    code: &str,
    item_id: Option<Uuid>,
) -> Result<Vec<MarketLotSummary>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_SUMMARIES.as_str());
    qb.push(" WHERE l.market_lot_code = ")
        .push_bind(code.to_owned());
    if let Some(item_id) = item_id {
        qb.push(" AND l.item_id = ").push_bind(item_id);
    }
    qb.push(GROUP_BY).push(" ORDER BY i.code");
    let rows: Vec<SummaryRow> = qb
        .build_query_as()
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    rows.into_iter().map(MarketLotSummary::try_from).collect()
}

pub(crate) async fn roots(
    conn: &mut PgConnection,
    code: &str,
    item_id: Option<Uuid>,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar(
        "SELECT id FROM lots WHERE market_lot_code = $1 \
         AND ($2::uuid IS NULL OR item_id = $2) ORDER BY mfg_date, lot_code",
    )
    .bind(code)
    .bind(item_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)
}

pub(crate) async fn detail(
    pool: &PgPool,
    code: &str,
    item_id: Option<Uuid>,
) -> Result<Option<MarketLotDetail>, RepoError> {
    let mut tx = trace::begin_read_only(pool).await?;
    let roots = roots(&mut tx, code, item_id).await?;
    if roots.is_empty() {
        return Ok(None);
    }
    let summaries = summaries(&mut tx, code, item_id).await?;
    let trace = trace::walk(
        &mut tx,
        roots,
        TraceDirection::Backward,
        TraceLimits::default(),
        true,
    )
    .await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Some(MarketLotDetail { summaries, trace }))
}
