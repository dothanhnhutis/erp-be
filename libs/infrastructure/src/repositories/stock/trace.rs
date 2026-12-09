//! Truy vết lô qua lệnh sản xuất (xem [`domain::entities::lot_trace`]).
//!
//! Duyệt theo từng cấp ([`TraceWalk`]): mỗi cấp một truy vấn liên kết cho cả frontier, tối đa
//! [`TRACE_MAX_DEPTH`](domain::entities::lot_trace::TRACE_MAX_DEPTH) + 1 truy vấn. Lượng tiêu hao
//! tính từ sổ kho (bút toán ISSUE của phiếu xuất gắn lệnh + PRODUCTION_RETURN, gồm cả bút toán
//! đảo), nên phiếu đã huỷ không tạo liên kết. Mọi truy vấn trong một transaction
//! `REPEATABLE READ READ ONLY`.

use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        lot_trace::{
            LotTrace, ReceiptOrigin, TraceBalance, TraceDirection, TraceDistribution, TraceLimits,
            TraceLink, TraceLot, TracePoRef, TraceWalk,
        },
        stock::{StockDocKind, StockDocRef},
        stock_issue::IssueType,
    },
    repositories::RepoError,
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{BIN_COLUMNS, BinCols, lot::fetch_lots, vendor_ref};
use crate::{persistence::error::map_sqlx_error, repositories::production::order::fetch_records};

/// Lệnh đã tiêu hao các lô `$1` (lượng ròng > 0) + lô ra của lệnh (chưa hoàn thành: NULL).
const FORWARD_LINKS: &str = r#"
    WITH c AS (
        SELECT m.lot_id, gi.production_order_id AS order_id, m.qty_base
        FROM inventory_movements m
        JOIN stock_issue_lines sil ON sil.id = m.issue_line_id
        JOIN stock_issues gi ON gi.id = sil.issue_id
        WHERE m.lot_id = ANY($1) AND gi.production_order_id IS NOT NULL
        UNION ALL
        SELECT m.lot_id, rt.production_order_id, m.qty_base
        FROM inventory_movements m
        JOIN production_return_lines rl ON rl.id = m.production_return_line_id
        JOIN production_returns rt ON rt.id = rl.return_id
        WHERE m.lot_id = ANY($1)
    )
    SELECT c.lot_id AS input_lot_id, c.order_id, ol.id AS output_lot_id,
           -sum(c.qty_base) AS qty_base
    FROM c LEFT JOIN lots ol ON ol.production_order_id = c.order_id
    GROUP BY c.lot_id, c.order_id, ol.id
    HAVING sum(c.qty_base) < 0
    ORDER BY c.lot_id, c.order_id
"#;

/// Lô vào (lượng ròng > 0) của lệnh đã sản xuất ra các lô `$1`.
const BACKWARD_LINKS: &str = r#"
    WITH o AS (
        SELECT l.id AS output_lot_id, l.production_order_id AS order_id
        FROM lots l
        WHERE l.id = ANY($1) AND l.production_order_id IS NOT NULL
    ),
    c AS (
        SELECT m.lot_id, gi.production_order_id AS order_id, m.qty_base
        FROM stock_issues gi
        JOIN stock_issue_lines sil ON sil.issue_id = gi.id
        JOIN inventory_movements m ON m.issue_line_id = sil.id
        WHERE gi.production_order_id IN (SELECT order_id FROM o)
        UNION ALL
        SELECT m.lot_id, rt.production_order_id, m.qty_base
        FROM production_returns rt
        JOIN production_return_lines rl ON rl.return_id = rt.id
        JOIN inventory_movements m ON m.production_return_line_id = rl.id
        WHERE rt.production_order_id IN (SELECT order_id FROM o)
    )
    SELECT c.lot_id AS input_lot_id, c.order_id, o.output_lot_id,
           -sum(c.qty_base) AS qty_base
    FROM c JOIN o ON o.order_id = c.order_id
    GROUP BY c.lot_id, c.order_id, o.output_lot_id
    HAVING sum(c.qty_base) < 0
    ORDER BY o.output_lot_id, c.order_id, c.lot_id
"#;

const LOT_ORDERS: &str = "SELECT id, production_order_id FROM lots WHERE id = ANY($1) AND production_order_id IS NOT NULL";

/// Nguồn phiếu nhập mua của các lô `$1`.
const RECEIPT_ORIGINS: &str = r#"
    SELECT grl.lot_id, gr.seller_name, gr.invoice_no, gr.invoice_date,
           gr.invoice_file_id IS NOT NULL AS has_invoice_file,
           v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name,
           v.is_active AS vendor_is_active, po.id AS po_id, po.po_number
    FROM goods_receipt_lines grl
    JOIN goods_receipts gr ON gr.id = grl.gr_id
    LEFT JOIN vendors v ON v.id = gr.vendor_id
    LEFT JOIN purchase_order_lines pol ON pol.id = grl.po_line_id
    LEFT JOIN purchase_orders po ON po.id = pol.po_id
    WHERE grl.lot_id = ANY($1)
"#;

/// Lượng đã xuất ra ngoài (khác PRODUCTION) của các lô `$1`, trừ phần đã đảo.
const DISTRIBUTIONS: &str = r#"
    SELECT m.lot_id, gi.id AS issue_id, gi.issue_number, gi.issue_type, gi.issued_at,
           gi.counterparty, v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name,
           v.is_active AS vendor_is_active, -sum(m.qty_base) AS qty_base
    FROM inventory_movements m
    JOIN stock_issue_lines sil ON sil.id = m.issue_line_id
    JOIN stock_issues gi ON gi.id = sil.issue_id
    LEFT JOIN vendors v ON v.id = gi.vendor_id
    WHERE m.lot_id = ANY($1) AND gi.issue_type <> 'PRODUCTION'
    GROUP BY m.lot_id, gi.id, v.id
    HAVING sum(m.qty_base) < 0
    ORDER BY gi.issued_at, gi.issue_number
"#;

static BALANCES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT sbal.lot_id, sbal.qty_base, sbal.reserved_qty_base, {BIN_COLUMNS} \
         FROM stock_balances sbal \
         JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE sbal.lot_id = ANY($1) AND sbal.qty_base > 0 \
         ORDER BY lo.code, z.code, sb.code"
    )
});

#[derive(sqlx::FromRow)]
struct LinkRow {
    input_lot_id: Uuid,
    order_id: Uuid,
    output_lot_id: Option<Uuid>,
    qty_base: Decimal,
}

#[derive(sqlx::FromRow)]
struct OriginRow {
    lot_id: Uuid,
    seller_name: Option<String>,
    invoice_no: Option<String>,
    invoice_date: Option<NaiveDate>,
    has_invoice_file: bool,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    po_id: Option<Uuid>,
    po_number: Option<String>,
}

#[derive(sqlx::FromRow)]
struct DistributionRow {
    lot_id: Uuid,
    issue_id: Uuid,
    issue_number: String,
    issue_type: String,
    issued_at: DateTime<Utc>,
    counterparty: Option<String>,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    qty_base: Decimal,
}

#[derive(sqlx::FromRow)]
struct BalanceRow {
    lot_id: Uuid,
    qty_base: Decimal,
    reserved_qty_base: Decimal,
    #[sqlx(flatten)]
    bin: BinCols,
}

async fn links(
    conn: &mut PgConnection,
    direction: TraceDirection,
    frontier: &[Uuid],
) -> Result<Vec<TraceLink>, RepoError> {
    let sql = match direction {
        TraceDirection::Forward => FORWARD_LINKS,
        TraceDirection::Backward => BACKWARD_LINKS,
    };
    let rows: Vec<LinkRow> = sqlx::query_as(sql)
        .bind(frontier)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|r| TraceLink {
            input_lot_id: r.input_lot_id,
            order_id: r.order_id,
            output_lot_id: r.output_lot_id,
            qty_base: r.qty_base.normalize(),
        })
        .collect())
}

async fn receipt_origins(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, ReceiptOrigin>, RepoError> {
    let rows: Vec<OriginRow> = sqlx::query_as(RECEIPT_ORIGINS)
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let purchase_order = match (r.po_id, r.po_number) {
                (Some(id), Some(po_number)) => Some(TracePoRef { id, po_number }),
                _ => None,
            };
            let origin = ReceiptOrigin {
                vendor: vendor_ref(
                    r.vendor_id,
                    r.vendor_code,
                    r.vendor_name,
                    r.vendor_is_active,
                ),
                seller_name: r.seller_name,
                invoice_no: r.invoice_no,
                invoice_date: r.invoice_date,
                has_invoice_file: r.has_invoice_file,
                purchase_order,
            };
            (r.lot_id, origin)
        })
        .collect())
}

async fn distributions(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<TraceDistribution>>, RepoError> {
    let rows: Vec<DistributionRow> = sqlx::query_as(DISTRIBUTIONS)
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut out: HashMap<Uuid, Vec<TraceDistribution>> = HashMap::new();
    for r in rows {
        out.entry(r.lot_id).or_default().push(TraceDistribution {
            issue: StockDocRef {
                kind: StockDocKind::Issue,
                id: r.issue_id,
                number: r.issue_number,
            },
            issue_type: IssueType::from_str(&r.issue_type)?,
            issued_at: r.issued_at,
            vendor: vendor_ref(
                r.vendor_id,
                r.vendor_code,
                r.vendor_name,
                r.vendor_is_active,
            ),
            counterparty: r.counterparty,
            qty_base: r.qty_base.normalize(),
        });
    }
    Ok(out)
}

async fn balances(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<TraceBalance>>, RepoError> {
    let rows: Vec<BalanceRow> = sqlx::query_as(BALANCES.as_str())
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut out: HashMap<Uuid, Vec<TraceBalance>> = HashMap::new();
    for r in rows {
        out.entry(r.lot_id).or_default().push(TraceBalance {
            bin: r.bin.try_into()?,
            qty_base: r.qty_base.normalize(),
            reserved_qty_base: r.reserved_qty_base.normalize(),
        });
    }
    Ok(out)
}

/// Transaction `REPEATABLE READ READ ONLY`: mọi truy vấn thấy cùng một trạng thái dữ liệu.
pub(crate) async fn begin_read_only(
    pool: &PgPool,
) -> Result<sqlx::Transaction<'static, Postgres>, RepoError> {
    let mut tx = pool.begin().await.map_err(map_sqlx_error)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
    Ok(tx)
}

/// Chạy trong transaction riêng (`REPEATABLE READ READ ONLY`).
pub(crate) async fn trace(
    pool: &PgPool,
    lot_id: Uuid,
    direction: TraceDirection,
    limits: TraceLimits,
) -> Result<Option<LotTrace>, RepoError> {
    let mut tx = begin_read_only(pool).await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM lots WHERE id = $1)")
        .bind(lot_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
    if !exists {
        return Ok(None);
    }
    let trace = walk(&mut tx, vec![lot_id], direction, limits, false).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Some(trace))
}

/// Duyệt từ các lô gốc `roots` (đã tồn tại). `root_outflows`: lấy thêm lượng xuất ra ngoài và
/// tồn cho các lô gốc (chiều xuôi luôn lấy cho mọi lô).
pub(crate) async fn walk(
    conn: &mut PgConnection,
    roots: Vec<Uuid>,
    direction: TraceDirection,
    limits: TraceLimits,
    root_outflows: bool,
) -> Result<LotTrace, RepoError> {
    let root_ids = roots.clone();
    let mut walk = TraceWalk::with_roots(roots, direction, limits);
    while !walk.frontier().is_empty() {
        let rows = links(conn, direction, walk.frontier()).await?;
        walk.absorb(rows);
    }
    let graph = walk.finish();

    let ids: Vec<Uuid> = graph.lots.iter().map(|(id, _)| *id).collect();
    let mut records: HashMap<Uuid, _> = fetch_lots(conn, &ids)
        .await?
        .into_iter()
        .map(|l| (l.id, l))
        .collect();
    let produced: HashMap<Uuid, Uuid> = sqlx::query_as::<_, (Uuid, Uuid)>(LOT_ORDERS)
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .collect();

    // Lệnh trong chuỗi + lệnh ra các lô trong chuỗi (lô gốc chiều xuôi, lô cuối chiều ngược).
    let mut order_ids = graph.order_ids.clone();
    let mut seen: HashSet<Uuid> = order_ids.iter().copied().collect();
    for (id, _) in &graph.lots {
        if let Some(order_id) = produced.get(id)
            && seen.insert(*order_id)
        {
            order_ids.push(*order_id);
        }
    }
    let orders = fetch_records(conn, &order_ids).await?;

    let (mut origins, mut dists, mut bals) = (HashMap::new(), HashMap::new(), HashMap::new());
    match direction {
        TraceDirection::Backward => {
            origins = receipt_origins(conn, &ids).await?;
            if root_outflows {
                dists = distributions(conn, &root_ids).await?;
                bals = balances(conn, &root_ids).await?;
            }
        }
        TraceDirection::Forward => {
            dists = distributions(conn, &ids).await?;
            bals = balances(conn, &ids).await?;
        }
    }

    let mut lots = Vec::with_capacity(graph.lots.len());
    for (id, depth) in graph.lots {
        let lot = records
            .remove(&id)
            .ok_or_else(|| RepoError::Unexpected(format!("lô {id} không đọc được").into()))?;
        lots.push(TraceLot {
            lot,
            depth,
            production_order_id: produced.get(&id).copied(),
            receipt: origins.remove(&id),
            distributions: dists.remove(&id).unwrap_or_default(),
            balances: bals.remove(&id).unwrap_or_default(),
        });
    }
    // Lô gốc đầu tiên, rồi theo cấp, cùng cấp theo mã lô.
    lots.sort_by(|a, b| (a.depth, &a.lot.lot_code).cmp(&(b.depth, &b.lot.lot_code)));

    Ok(LotTrace {
        direction,
        lots,
        orders,
        links: graph.links,
        truncated: graph.truncated,
    })
}
