use std::{collections::HashMap, sync::LazyLock};

use domain::{
    entities::{
        lot_trace::{TraceDirection, TraceLimits},
        recall::{LotRecall, RecallDelivery, RecallLot, RecallShipment, group_recall},
        stock::{StockDocKind, StockDocRef},
    },
    errors::DomainError,
    repositories::RepoError,
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{ITEM_COLUMNS, ItemCols, market_lot, trace};
use crate::{
    persistence::error::map_sqlx_error,
    repositories::sales::{customer::fetch_customers, sales_order_ref},
};

static SELECT_LOTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT l.id, l.lot_code, {ITEM_COLUMNS} FROM lots l \
         JOIN items i ON i.id = l.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE l.id = ANY($1)"
    )
});

static SHIPMENTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        r#"
        WITH shipped AS (
            SELECT sil.issue_id, m.lot_id, -sum(m.qty_base) AS qty_base
            FROM inventory_movements m
            JOIN stock_issue_lines sil ON sil.id = m.issue_line_id
            JOIN stock_issues gi ON gi.id = sil.issue_id
            WHERE m.lot_id = ANY($1) AND gi.issue_type = 'SALE'
            GROUP BY sil.issue_id, m.lot_id
            HAVING sum(m.qty_base) < 0
        ),
        returned AS (
            SELECT r.issue_id, m.lot_id, sum(m.qty_base) AS qty_base
            FROM inventory_movements m
            JOIN customer_return_lines rl ON rl.id = m.customer_return_line_id
            JOIN customer_returns r ON r.id = rl.return_id
            WHERE m.lot_id = ANY($1) AND m.movement_type = 'CUSTOMER_RETURN'
            GROUP BY r.issue_id, m.lot_id
        )
        SELECT gi.customer_id, gi.counterparty, gi.id AS issue_id, gi.issue_number, gi.issued_at,
               so.id AS so_id, so.so_number, l.lot_code, shipped.qty_base,
               COALESCE(returned.qty_base, 0) AS returned_qty_base, {ITEM_COLUMNS}
        FROM shipped
        LEFT JOIN returned ON returned.issue_id = shipped.issue_id
                          AND returned.lot_id = shipped.lot_id
        JOIN stock_issues gi ON gi.id = shipped.issue_id
        LEFT JOIN sales_orders so ON so.id = gi.sales_order_id
        JOIN lots l ON l.id = shipped.lot_id
        JOIN items i ON i.id = l.item_id
        JOIN uoms bu ON bu.id = i.base_uom_id
        ORDER BY gi.issued_at, gi.issue_number, l.lot_code
        "#
    )
});

#[derive(sqlx::FromRow)]
struct LotRow {
    id: Uuid,
    lot_code: String,
    #[sqlx(flatten)]
    item: ItemCols,
}

#[derive(sqlx::FromRow)]
struct ShipmentRow {
    customer_id: Option<Uuid>,
    counterparty: Option<String>,
    issue_id: Uuid,
    issue_number: String,
    issued_at: DateTime<Utc>,
    so_id: Option<Uuid>,
    so_number: Option<String>,
    lot_code: String,
    qty_base: Decimal,
    returned_qty_base: Decimal,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<ShipmentRow> for RecallShipment {
    type Error = DomainError;
    fn try_from(r: ShipmentRow) -> Result<Self, Self::Error> {
        Ok(RecallShipment {
            customer_id: r.customer_id,
            counterparty: r.counterparty,
            item: r.item.try_into()?,
            returned_qty_base: r.returned_qty_base,
            delivery: RecallDelivery {
                issue: StockDocRef {
                    kind: StockDocKind::Issue,
                    id: r.issue_id,
                    number: r.issue_number,
                    production_order_id: None,
                },
                issued_at: r.issued_at,
                lot_code: r.lot_code,
                qty_base: r.qty_base,
                sales_order: sales_order_ref(r.so_id, r.so_number),
            },
        })
    }
}

async fn recall(
    conn: &mut PgConnection,
    roots: Vec<Uuid>,
    limits: TraceLimits,
) -> Result<LotRecall, RepoError> {
    let graph = trace::reachable(conn, roots, TraceDirection::Forward, limits).await?;
    let ids: Vec<Uuid> = graph.lots.iter().map(|(id, _)| *id).collect();
    let mut found: HashMap<Uuid, LotRow> = sqlx::query_as::<_, LotRow>(SELECT_LOTS.as_str())
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    let lots = ids
        .iter()
        .filter_map(|id| found.remove(id))
        .map(|r| {
            Ok(RecallLot {
                id: r.id,
                lot_code: r.lot_code,
                item: r.item.try_into()?,
            })
        })
        .collect::<Result<_, DomainError>>()?;
    let shipments = sqlx::query_as::<_, ShipmentRow>(SHIPMENTS.as_str())
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .map(RecallShipment::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    let mut customer_ids: Vec<Uuid> = shipments.iter().filter_map(|s| s.customer_id).collect();
    customer_ids.sort_unstable();
    customer_ids.dedup();
    let customers = fetch_customers(conn, &customer_ids).await?;
    Ok(LotRecall {
        lots,
        customers: group_recall(shipments, customers),
        truncated: graph.truncated,
    })
}

pub(crate) async fn of_lot(
    pool: &PgPool,
    lot_id: Uuid,
    limits: TraceLimits,
) -> Result<Option<LotRecall>, RepoError> {
    let mut tx = trace::begin_read_only(pool).await?;
    if !trace::lot_exists(&mut tx, lot_id).await? {
        return Ok(None);
    }
    let found = recall(&mut tx, vec![lot_id], limits).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Some(found))
}

pub(crate) async fn of_market_lot(
    pool: &PgPool,
    code: &str,
    item_id: Option<Uuid>,
    limits: TraceLimits,
) -> Result<Option<LotRecall>, RepoError> {
    let mut tx = trace::begin_read_only(pool).await?;
    let roots = market_lot::roots(&mut tx, code, item_id).await?;
    if roots.is_empty() {
        return Ok(None);
    }
    let found = recall(&mut tx, roots, limits).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Some(found))
}
