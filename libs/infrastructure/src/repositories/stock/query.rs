//! Tra cứu: tồn hiện tại (`stock_balances`), sổ kho, thẻ kho, nhập – xuất – tồn.
//!
//! Nhập / xuất theo LOẠI bút toán, không theo dấu: bút toán đảo của phiếu nhập là "nhập âm",
//! của phiếu xuất là "xuất âm". Điều chỉnh: theo dấu của bút toán gốc. Chuyển kho có cả hai đầu
//! trong phạm vi đang xem là nội bộ → bỏ khỏi nhập / xuất (tổng của chúng luôn bằng 0).
//! Ngày lọc là ngày theo giờ Việt Nam, tính cả hai đầu.
//!
//! Tồn đầu của thẻ kho / nhập – xuất – tồn = tồn cuối của kỳ khoá gần nhất kết thúc trước ngày
//! bắt đầu (ảnh chụp `inventory_period_balances`) + bút toán từ sau kỳ đó tới trước ngày bắt đầu;
//! không cộng lại từ đầu sổ. Chuyển kho nội bộ không làm đổi tổng nên ảnh chụp theo (lô, vị trí)
//! lọc theo phạm vi cho đúng số như cộng từ sổ.

use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        purchase_order::UserRef,
        stock::{
            BalanceRecord, MovementRecord, MovementType, StockCard, StockCardEntry, StockDocKind,
            StockDocRef, StockSummaryRow, StockTotals,
        },
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock::{
            BalanceFilter, BalanceSort, LotSpan, MovementFilter, StockCardQuery, StockQueryRepo,
            StockSummaryFilter,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::query::{Where, contains_pattern, order_by, push_contains_any},
    repositories::catalog::count,
};

#[derive(Clone)]
pub struct PgStockQueryRepo {
    pool: PgPool,
}

impl PgStockQueryRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Chiều nhập của bút toán `m` (xem đầu file).
const IS_IN: &str = "CASE \
     WHEN m.movement_type IN ('OPENING', 'RECEIPT', 'TRANSFER_IN', 'PRODUCTION_IN', \
                              'PRODUCTION_RETURN') THEN TRUE \
     WHEN m.movement_type = 'ADJUSTMENT' THEN \
         (CASE WHEN m.reverses_movement_id IS NULL THEN m.qty_base ELSE -m.qty_base END) > 0 \
     ELSE FALSE END";

/// Bút toán điều chỉnh giá vốn (lượng 0): không là nhập cũng không là xuất.
const IS_ADJ: &str = "m.movement_type = 'COST_ADJUSTMENT'";

/// Vị trí đi / đến của bút toán chuyển kho (`fz`, `tz`) + khu của chính bút toán (`mz`).
const SCOPE_JOINS: &str = "JOIN storage_bins mb ON mb.id = m.storage_bin_id \
     JOIN warehouse_zones mz ON mz.id = mb.zone_id \
     LEFT JOIN stock_transfer_lines tl ON tl.id = m.transfer_line_id \
     LEFT JOIN storage_bins fb ON fb.id = tl.from_bin_id \
     LEFT JOIN warehouse_zones fz ON fz.id = fb.zone_id \
     LEFT JOIN storage_bins tb ON tb.id = tl.to_bin_id \
     LEFT JOIN warehouse_zones tz ON tz.id = tb.zone_id";

/// Loại / id / số chứng từ của bút toán `m` (đọc kèm [`DOC_JOINS`]).
pub(crate) const DOC_COLUMNS: &str = "CASE WHEN m.opening_line_id IS NOT NULL THEN 'OPENING' \
     WHEN m.gr_line_id IS NOT NULL THEN 'GOODS_RECEIPT' \
     WHEN m.transfer_line_id IS NOT NULL THEN 'TRANSFER' \
     WHEN m.issue_line_id IS NOT NULL THEN 'ISSUE' \
     WHEN m.count_line_id IS NOT NULL THEN 'COUNT' \
     WHEN m.production_receipt_id IS NOT NULL THEN 'PRODUCTION_RECEIPT' \
     WHEN m.production_return_line_id IS NOT NULL THEN 'PRODUCTION_RETURN' \
     WHEN m.cost_adjustment_id IS NOT NULL THEN 'VENDOR_INVOICE' \
     ELSE 'ADJUSTMENT' END AS doc_kind, \
     COALESCE(so.id, gr.id, st.id, si.id, sc.id, sa.id, prc.id, prt.id, vi.id) AS doc_id, \
     COALESCE(so.opening_number, gr.gr_number, st.transfer_number, si.issue_number, \
              sc.count_number, sa.adjustment_number, prc.receipt_number, \
              prt.return_number, vi.invoice_number) AS doc_number";

/// Cột của một bút toán (đọc kèm [`MOVEMENT_JOINS`]).
static MOVEMENT_COLUMNS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "m.id, m.movement_type, m.movement_at, m.qty_base, m.unit_cost_vnd, m.value_vnd, \
         m.reverses_movement_id, m.notes, m.created_at, \
         cu.id AS created_by_id, cu.username AS created_by_username, \
         cu.email AS created_by_email, \
         {DOC_COLUMNS}, \
         {ITEM_COLUMNS}, {LOT_SUMMARY_COLUMNS}, {BIN_COLUMNS}"
    )
});

/// Chứng từ nguồn của bút toán `m`: `si` = phiếu xuất (đủ cột cho [`DOC_COLUMNS`]).
pub(crate) const DOC_JOINS: &str = "LEFT JOIN stock_opening_lines sol ON sol.id = m.opening_line_id \
     LEFT JOIN stock_openings so ON so.id = sol.opening_id \
     LEFT JOIN goods_receipt_lines grl ON grl.id = m.gr_line_id \
     LEFT JOIN goods_receipts gr ON gr.id = grl.gr_id \
     LEFT JOIN stock_transfer_lines stl ON stl.id = m.transfer_line_id \
     LEFT JOIN stock_transfers st ON st.id = stl.transfer_id \
     LEFT JOIN stock_issue_lines sil ON sil.id = m.issue_line_id \
     LEFT JOIN stock_issues si ON si.id = sil.issue_id \
     LEFT JOIN stock_count_lines scl ON scl.id = m.count_line_id \
     LEFT JOIN stock_counts sc ON sc.id = scl.count_id \
     LEFT JOIN stock_adjustment_lines sal ON sal.id = m.adjustment_line_id \
     LEFT JOIN stock_adjustments sa ON sa.id = sal.adjustment_id \
     LEFT JOIN production_receipts prc ON prc.id = m.production_receipt_id \
     LEFT JOIN production_return_lines prl ON prl.id = m.production_return_line_id \
     LEFT JOIN production_returns prt ON prt.id = prl.return_id \
     LEFT JOIN lot_cost_adjustments lca ON lca.id = m.cost_adjustment_id \
     LEFT JOIN vendor_invoices vi ON vi.id = lca.invoice_id";

static MOVEMENT_JOINS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "JOIN users cu ON cu.id = m.created_by \
         JOIN items i ON i.id = m.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN lots l ON l.id = m.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN storage_bins sb ON sb.id = m.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         {DOC_JOINS}"
    )
});

/// Hàng của lô + ngày (giờ VN) của bút toán đầu tiên, chưa có bút toán thì ngày nhận lô.
const LOT_SPAN: &str = "SELECT l.item_id, \
     (COALESCE((SELECT min(m.movement_at) FROM inventory_movements m WHERE m.lot_id = l.id), \
               l.received_at) AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE \
     FROM lots l WHERE l.id = $1";

static SELECT_MOVEMENTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {} FROM inventory_movements m {}",
        *MOVEMENT_COLUMNS, *MOVEMENT_JOINS
    )
});

/// Kỳ khoá gần nhất kết thúc trước ngày `{FROM}` (`period` NULL = chưa có) + thời điểm bắt đầu
/// cộng bút toán (sau kỳ đó; chưa có kỳ thì từ đầu sổ).
const SINCE: &str = r#"
    since AS (
        SELECT p.period,
               COALESCE((p.period + INTERVAL '1 month')::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh',
                        '-infinity') AS at
        FROM (SELECT max(period) AS period FROM inventory_periods
              WHERE status = 'CLOSED' AND period < date_trunc('month', {FROM}::TIMESTAMP)::DATE) p
    )
"#;

/// Bút toán của thẻ kho: `$1` hàng, `$2` lô, `$3` vị trí, `$4` kho, `$5` từ ngày, `$6` tới ngày.
/// Chọn theo vị trí thì không có chuyển kho nội bộ (đi và đến luôn khác vị trí).
/// `base` = tồn cuối kỳ khoá (ảnh chụp) trong phạm vi.
const CARD_SCOPED: &str = r#"
    WITH {SINCE},
    base AS (
        SELECT COALESCE(sum(b.qty_base), 0) AS qty, COALESCE(sum(b.value_vnd), 0) AS value
        FROM inventory_period_balances b
        JOIN storage_bins bb ON bb.id = b.storage_bin_id
        JOIN warehouse_zones bz ON bz.id = bb.zone_id
        WHERE b.period = (SELECT period FROM since) AND b.item_id = $1
          AND ($2::UUID IS NULL OR b.lot_id = $2)
          AND ($3::UUID IS NULL OR b.storage_bin_id = $3)
          AND ($4::UUID IS NULL OR bz.location_id = $4)
    ),
    scoped AS (
        SELECT m.id, m.qty_base, m.value_vnd, m.movement_at,
               m.movement_at >= ($5::DATE)::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh' AS in_range,
               {IS_IN} AS is_in, {IS_ADJ} AS is_adj
        FROM inventory_movements m
        {SCOPE_JOINS}
        WHERE m.item_id = $1
          AND ($2::UUID IS NULL OR m.lot_id = $2)
          AND ($3::UUID IS NULL OR m.storage_bin_id = $3)
          AND ($4::UUID IS NULL OR mz.location_id = $4)
          AND m.movement_at >= (SELECT at FROM since)
          AND m.movement_at < ($6::DATE + 1)::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'
          AND NOT (m.transfer_line_id IS NOT NULL AND $3::UUID IS NULL
                   AND ($4::UUID IS NULL OR (fz.location_id = $4 AND tz.location_id = $4)))
    )
"#;

static CARD_TOTALS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} SELECT \
         (SELECT qty FROM base) \
             + COALESCE(sum(qty_base) FILTER (WHERE NOT in_range), 0) AS opening_qty, \
         (SELECT value FROM base) \
             + COALESCE(sum(value_vnd) FILTER (WHERE NOT in_range), 0) AS opening_value, \
         COALESCE(sum(qty_base) FILTER (WHERE in_range AND is_in), 0) AS in_qty, \
         COALESCE(sum(value_vnd) FILTER (WHERE in_range AND is_in), 0) AS in_value, \
         COALESCE(sum(-qty_base) FILTER (WHERE in_range AND NOT is_in AND NOT is_adj), 0) \
             AS out_qty, \
         COALESCE(sum(-value_vnd) FILTER (WHERE in_range AND NOT is_in AND NOT is_adj), 0) \
             AS out_value, \
         COALESCE(sum(value_vnd) FILTER (WHERE in_range AND is_adj), 0) AS adjust_value, \
         count(*) FILTER (WHERE in_range) AS entry_count \
         FROM scoped",
        card_scoped()
    )
});

/// `$7` LIMIT, `$8` OFFSET. Tồn luỹ kế tính trên mọi dòng trong khoảng trước khi cắt trang.
static CARD_ENTRIES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{}, rng AS ( \
             SELECT s.id, s.is_in, s.is_adj, \
                    sum(s.qty_base) OVER w AS run_qty, sum(s.value_vnd) OVER w AS run_value \
             FROM scoped s WHERE s.in_range \
             WINDOW w AS (ORDER BY s.movement_at, s.id ROWS UNBOUNDED PRECEDING) \
         ) \
         SELECT {}, rng.is_in, rng.is_adj, rng.run_qty, rng.run_value \
         FROM rng JOIN inventory_movements m ON m.id = rng.id {} \
         ORDER BY m.movement_at, m.id LIMIT $7 OFFSET $8",
        card_scoped(),
        *MOVEMENT_COLUMNS,
        *MOVEMENT_JOINS
    )
});

fn card_scoped() -> String {
    CARD_SCOPED
        .replace("{SINCE}", &SINCE.replace("{FROM}", "$5"))
        .replace("{IS_IN}", IS_IN)
        .replace("{IS_ADJ}", IS_ADJ)
        .replace("{SCOPE_JOINS}", SCOPE_JOINS)
}

/// Nhập – xuất – tồn: `$1` từ ngày, `$2` tới ngày, `$3` kho, `$4` loại hàng, `$5` mẫu tìm kiếm.
static SUMMARY_BASE: LazyLock<String> = LazyLock::new(|| {
    format!(
        r#"
        WITH {since},
        base AS (
            SELECT b.item_id, sum(b.qty_base) AS qty, sum(b.value_vnd) AS value
            FROM inventory_period_balances b
            JOIN storage_bins bb ON bb.id = b.storage_bin_id
            JOIN warehouse_zones bz ON bz.id = bb.zone_id
            WHERE b.period = (SELECT period FROM since)
              AND ($3::UUID IS NULL OR bz.location_id = $3)
            GROUP BY b.item_id
        ),
        scoped AS (
            SELECT m.item_id, m.qty_base, m.value_vnd,
                   m.movement_at >= ($1::DATE)::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh' AS in_range,
                   {IS_IN} AS is_in, {IS_ADJ} AS is_adj
            FROM inventory_movements m
            {SCOPE_JOINS}
            WHERE m.movement_at >= (SELECT at FROM since)
              AND m.movement_at < ($2::DATE + 1)::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'
              AND ($3::UUID IS NULL OR mz.location_id = $3)
              AND NOT (m.transfer_line_id IS NOT NULL
                       AND ($3::UUID IS NULL OR (fz.location_id = $3 AND tz.location_id = $3)))
        ),
        mv AS (
            SELECT item_id,
                   COALESCE(sum(qty_base) FILTER (WHERE NOT in_range), 0) AS opening_qty,
                   COALESCE(sum(value_vnd) FILTER (WHERE NOT in_range), 0) AS opening_value,
                   COALESCE(sum(qty_base) FILTER (WHERE in_range AND is_in), 0) AS in_qty,
                   COALESCE(sum(value_vnd) FILTER (WHERE in_range AND is_in), 0) AS in_value,
                   COALESCE(sum(-qty_base) FILTER (WHERE in_range AND NOT is_in AND NOT is_adj), 0)
                       AS out_qty,
                   COALESCE(sum(-value_vnd) FILTER (WHERE in_range AND NOT is_in AND NOT is_adj), 0)
                       AS out_value,
                   COALESCE(sum(value_vnd) FILTER (WHERE in_range AND is_adj), 0) AS adjust_value
            FROM scoped
            GROUP BY item_id
        ),
        agg AS (
            SELECT COALESCE(mv.item_id, base.item_id) AS item_id,
                   COALESCE(mv.opening_qty, 0) + COALESCE(base.qty, 0) AS opening_qty,
                   COALESCE(mv.opening_value, 0) + COALESCE(base.value, 0) AS opening_value,
                   COALESCE(mv.in_qty, 0) AS in_qty,
                   COALESCE(mv.in_value, 0) AS in_value,
                   COALESCE(mv.out_qty, 0) AS out_qty,
                   COALESCE(mv.out_value, 0) AS out_value,
                   COALESCE(mv.adjust_value, 0) AS adjust_value
            FROM mv FULL JOIN base ON base.item_id = mv.item_id
        )
        "#,
        since = SINCE.replace("{FROM}", "$1")
    )
});

const SUMMARY_FROM: &str = r#"
    FROM agg
    JOIN items i ON i.id = agg.item_id
    JOIN uoms bu ON bu.id = i.base_uom_id
    WHERE ($4::VARCHAR IS NULL OR i.item_type = $4)
      AND ($5::VARCHAR IS NULL OR i.code ILIKE $5 ESCAPE '\' OR i.name ILIKE $5 ESCAPE '\')
      AND (agg.opening_qty <> 0 OR agg.opening_value <> 0 OR agg.in_qty <> 0
           OR agg.in_value <> 0 OR agg.out_qty <> 0 OR agg.out_value <> 0
           OR agg.adjust_value <> 0)
"#;

static SUMMARY_ROWS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} SELECT agg.opening_qty, agg.opening_value, agg.in_qty, agg.in_value, agg.out_qty, \
         agg.out_value, agg.adjust_value, {ITEM_COLUMNS} {SUMMARY_FROM} ORDER BY i.code, i.id LIMIT $6 OFFSET $7",
        *SUMMARY_BASE
    )
});

static SUMMARY_COUNT: LazyLock<String> =
    LazyLock::new(|| format!("{} SELECT count(*) {SUMMARY_FROM}", *SUMMARY_BASE));

static SELECT_ITEM: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {ITEM_COLUMNS} FROM items i JOIN uoms bu ON bu.id = i.base_uom_id WHERE i.id = $1"
    )
});

static SELECT_BALANCES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT sbal.qty_base, sbal.reserved_qty_base, l.unit_cost_vnd, \
         round(sbal.qty_base * l.unit_cost_vnd, 2) AS value_vnd, sbal.updated_at, {ITEM_COLUMNS}, {LOT_SUMMARY_COLUMNS}, {BIN_COLUMNS} {BALANCE_FROM}"
    )
});

const BALANCE_FROM: &str = "FROM stock_balances sbal \
     JOIN lots l ON l.id = sbal.lot_id \
     LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
     JOIN items i ON i.id = sbal.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id \
     JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
     JOIN warehouse_zones z ON z.id = sb.zone_id \
     JOIN locations lo ON lo.id = z.location_id";

// ---------------------------------------------------------------- dòng đọc

#[derive(sqlx::FromRow)]
struct MovementRow {
    id: Uuid,
    movement_type: String,
    movement_at: DateTime<Utc>,
    qty_base: Decimal,
    unit_cost_vnd: Decimal,
    value_vnd: Decimal,
    reverses_movement_id: Option<Uuid>,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    doc_kind: String,
    doc_id: Uuid,
    doc_number: String,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

impl TryFrom<MovementRow> for MovementRecord {
    type Error = DomainError;
    fn try_from(r: MovementRow) -> Result<Self, Self::Error> {
        Ok(MovementRecord {
            id: r.id,
            movement_type: MovementType::from_str(&r.movement_type)?,
            movement_at: r.movement_at,
            item: r.item.try_into()?,
            lot: r.lot.try_into()?,
            bin: r.bin.try_into()?,
            qty_base: r.qty_base,
            unit_cost_vnd: r.unit_cost_vnd,
            value_vnd: r.value_vnd,
            document: StockDocRef {
                kind: StockDocKind::from_str(&r.doc_kind)?,
                id: r.doc_id,
                number: r.doc_number,
            },
            reverses_movement_id: r.reverses_movement_id,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            notes: r.notes,
            created_at: r.created_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct CardEntryRow {
    #[sqlx(flatten)]
    movement: MovementRow,
    is_in: bool,
    is_adj: bool,
    run_qty: Decimal,
    run_value: Decimal,
}

#[derive(sqlx::FromRow)]
struct TotalsRow {
    opening_qty: Decimal,
    opening_value: Decimal,
    in_qty: Decimal,
    in_value: Decimal,
    out_qty: Decimal,
    out_value: Decimal,
    adjust_value: Decimal,
}

impl From<TotalsRow> for StockTotals {
    fn from(t: TotalsRow) -> Self {
        StockTotals {
            opening_qty: t.opening_qty.normalize(),
            opening_value: t.opening_value.normalize(),
            in_qty: t.in_qty.normalize(),
            in_value: t.in_value.normalize(),
            out_qty: t.out_qty.normalize(),
            out_value: t.out_value.normalize(),
            adjust_value: t.adjust_value.normalize(),
            closing_qty: (t.opening_qty + t.in_qty - t.out_qty).normalize(),
            closing_value: (t.opening_value + t.in_value - t.out_value + t.adjust_value)
                .normalize(),
        }
    }
}

#[derive(sqlx::FromRow)]
struct CardTotalsRow {
    #[sqlx(flatten)]
    totals: TotalsRow,
    entry_count: i64,
}

#[derive(sqlx::FromRow)]
struct SummaryRow {
    #[sqlx(flatten)]
    totals: TotalsRow,
    #[sqlx(flatten)]
    item: ItemCols,
}

#[derive(sqlx::FromRow)]
struct BalanceRow {
    qty_base: Decimal,
    reserved_qty_base: Decimal,
    unit_cost_vnd: Decimal,
    value_vnd: Decimal,
    updated_at: DateTime<Utc>,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

impl TryFrom<BalanceRow> for BalanceRecord {
    type Error = DomainError;
    fn try_from(r: BalanceRow) -> Result<Self, Self::Error> {
        Ok(BalanceRecord {
            item: r.item.try_into()?,
            lot: r.lot.try_into()?,
            bin: r.bin.try_into()?,
            qty_base: r.qty_base,
            reserved_qty_base: r.reserved_qty_base,
            unit_cost_vnd: r.unit_cost_vnd,
            value_vnd: r.value_vnd,
            updated_at: r.updated_at,
        })
    }
}

// ---------------------------------------------------------------- lọc

/// `m.movement_at` trong khoảng ngày (giờ Việt Nam, cả hai đầu).
fn push_date_range(
    cond: &mut Where,
    qb: &mut QueryBuilder<Postgres>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) {
    if let Some(from) = from {
        cond.next(qb)
            .push("m.movement_at >= (")
            .push_bind(from)
            .push("::DATE)::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'");
    }
    if let Some(to) = to {
        cond.next(qb)
            .push("m.movement_at < (")
            .push_bind(to)
            .push("::DATE + 1)::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'");
    }
}

fn push_movement_filters(qb: &mut QueryBuilder<Postgres>, f: &MovementFilter) {
    let mut cond = Where::default();
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("m.item_id = ").push_bind(item_id);
    }
    if let Some(lot_id) = f.lot_id {
        cond.next(qb).push("m.lot_id = ").push_bind(lot_id);
    }
    if let Some(bin_id) = f.storage_bin_id {
        cond.next(qb).push("m.storage_bin_id = ").push_bind(bin_id);
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push("z.location_id = ")
            .push_bind(location_id);
    }
    if let Some(t) = f.movement_type {
        cond.next(qb)
            .push("m.movement_type = ")
            .push_bind(t.as_str());
    }
    push_date_range(&mut cond, qb, f.from, f.to);
}

fn push_balance_filters(qb: &mut QueryBuilder<Postgres>, f: &BalanceFilter) {
    let mut cond = Where::default();
    if !f.include_zero {
        cond.next(qb).push("sbal.qty_base > 0");
    }
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["i.code", "i.name", "l.lot_code", "vl.vendor_lot_code"],
            q,
        );
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("sbal.item_id = ").push_bind(item_id);
    }
    if let Some(lot_id) = f.lot_id {
        cond.next(qb).push("sbal.lot_id = ").push_bind(lot_id);
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push("z.location_id = ")
            .push_bind(location_id);
    }
    if let Some(zone_id) = f.zone_id {
        cond.next(qb).push("sb.zone_id = ").push_bind(zone_id);
    }
    if let Some(bin_id) = f.storage_bin_id {
        cond.next(qb)
            .push("sbal.storage_bin_id = ")
            .push_bind(bin_id);
    }
    if let Some(t) = f.item_type {
        cond.next(qb).push("i.item_type = ").push_bind(t.as_str());
    }
    if let Some(s) = f.lot_status {
        cond.next(qb).push("l.status = ").push_bind(s.as_str());
    }
    if let Some(t) = f.bin_type {
        cond.next(qb).push("sb.bin_type = ").push_bind(t.as_str());
    }
    if let Some(before) = f.expires_before {
        cond.next(qb)
            .push("COALESCE(l.expiry_date, vl.expiry_date) < ")
            .push_bind(before);
    }
}

fn balance_order_by(f: &BalanceFilter) -> String {
    let mut sql = order_by(
        &f.sort,
        |sort| match sort {
            BalanceSort::ItemCode => ("i.code", ""),
            BalanceSort::LotCode => ("l.lot_code", ""),
            BalanceSort::ExpiryDate => ("COALESCE(l.expiry_date, vl.expiry_date)", " NULLS LAST"),
            BalanceSort::ReceivedAt => ("l.received_at", ""),
            BalanceSort::BinCode => ("lo.code || '/' || z.code || '/' || sb.code", ""),
            BalanceSort::QtyBase => ("sbal.qty_base", ""),
        },
        "sbal.lot_id",
    );
    sql.push_str(", sbal.storage_bin_id");
    sql
}

// ---------------------------------------------------------------- repo

impl StockQueryRepo for PgStockQueryRepo {
    async fn balances(
        &self,
        filter: &BalanceFilter,
        page: PageRequest,
    ) -> Result<Paged<BalanceRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(format!("SELECT count(*) {BALANCE_FROM}"));
        push_balance_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_BALANCES.as_str());
        push_balance_filters(&mut rows, filter);
        rows.push(balance_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<BalanceRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(BalanceRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn movements(
        &self,
        filter: &MovementFilter,
        page: PageRequest,
    ) -> Result<Paged<MovementRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM inventory_movements m \
             JOIN storage_bins sb ON sb.id = m.storage_bin_id \
             JOIN warehouse_zones z ON z.id = sb.zone_id",
        );
        push_movement_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_MOVEMENTS.as_str());
        push_movement_filters(&mut rows, filter);
        rows.push(" ORDER BY m.movement_at DESC, m.id DESC LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<MovementRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(MovementRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn stock_card(
        &self,
        query: StockCardQuery,
        page: PageRequest,
    ) -> Result<Option<StockCard>, RepoError> {
        let item: Option<ItemCols> = sqlx::query_as(SELECT_ITEM.as_str())
            .bind(query.item_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let Some(item) = item else {
            return Ok(None);
        };

        let scope = query.scope;
        let totals: CardTotalsRow = sqlx::query_as(CARD_TOTALS.as_str())
            .bind(query.item_id)
            .bind(scope.lot_id)
            .bind(scope.storage_bin_id)
            .bind(scope.location_id)
            .bind(query.from)
            .bind(query.to)
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let (opening_qty, opening_value) = (totals.totals.opening_qty, totals.totals.opening_value);

        let rows: Vec<CardEntryRow> = sqlx::query_as(CARD_ENTRIES.as_str())
            .bind(query.item_id)
            .bind(scope.lot_id)
            .bind(scope.storage_bin_id)
            .bind(scope.location_id)
            .bind(query.from)
            .bind(query.to)
            .bind(page.limit())
            .bind(page.offset())
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let entries = rows
            .into_iter()
            .map(|r| {
                let qty = r.movement.qty_base;
                let value = r.movement.value_vnd;
                let z = Decimal::ZERO;
                let (in_qty, out_qty, in_value, out_value, adjust_value) = if r.is_adj {
                    (z, z, z, z, value)
                } else if r.is_in {
                    (qty, z, value, z, z)
                } else {
                    (z, -qty, z, -value, z)
                };
                Ok(StockCardEntry {
                    movement: r.movement.try_into()?,
                    in_qty: in_qty.normalize(),
                    out_qty: out_qty.normalize(),
                    in_value: in_value.normalize(),
                    out_value: out_value.normalize(),
                    adjust_value: adjust_value.normalize(),
                    balance_qty: (opening_qty + r.run_qty).normalize(),
                    balance_value: (opening_value + r.run_value).normalize(),
                })
            })
            .collect::<Result<_, DomainError>>()?;

        Ok(Some(StockCard {
            item: item.try_into()?,
            entry_count: count(totals.entry_count),
            totals: totals.totals.into(),
            entries,
        }))
    }

    async fn summary(
        &self,
        filter: &StockSummaryFilter,
        page: PageRequest,
    ) -> Result<Paged<StockSummaryRow>, RepoError> {
        let item_type = filter.item_type.map(|t| t.as_str());
        let pattern = filter.q.as_deref().map(contains_pattern);
        let total: i64 = sqlx::query_scalar(SUMMARY_COUNT.as_str())
            .bind(filter.from)
            .bind(filter.to)
            .bind(filter.location_id)
            .bind(item_type)
            .bind(pattern.as_deref())
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let rows: Vec<SummaryRow> = sqlx::query_as(SUMMARY_ROWS.as_str())
            .bind(filter.from)
            .bind(filter.to)
            .bind(filter.location_id)
            .bind(item_type)
            .bind(pattern.as_deref())
            .bind(page.limit())
            .bind(page.offset())
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: rows
                .into_iter()
                .map(|r| {
                    Ok(StockSummaryRow {
                        item: r.item.try_into()?,
                        totals: r.totals.into(),
                    })
                })
                .collect::<Result<_, DomainError>>()?,
            total: count(total),
        })
    }

    async fn lot_span(&self, lot_id: Uuid) -> Result<Option<LotSpan>, RepoError> {
        let row: Option<(Uuid, NaiveDate)> = sqlx::query_as(LOT_SPAN)
            .bind(lot_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(row.map(|(item_id, first_date)| LotSpan {
            item_id,
            first_date,
        }))
    }
}
