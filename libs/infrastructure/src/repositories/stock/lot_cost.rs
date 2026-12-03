//! Điều chỉnh giá vốn lô (do hoá đơn NCC): ghi (`apply_cost_adjustment`, trong transaction của
//! hoá đơn) + tra cứu (`PgLotCostRepo`).
//!
//! Alias riêng: `a` = lot_cost_adjustments, `inv` = vendor_invoices, `v` = NCC của hoá đơn.

use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        lot_cost::{
            CostConsumption, CostInvoiceRef, LotCostAdjustmentDetail, LotCostAdjustmentRecord,
        },
        production::ProductionOrderRef,
        purchase_order::UserRef,
        stock::{MovementType, StockDocKind, StockDocRef},
        stock_issue::IssueType,
        vendor::VendorRef,
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        lot_cost::{LotCostFilter, LotCostRepo},
    },
};
use rust_decimal::{Decimal, RoundingStrategy};
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{
    ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols,
    query::{DOC_COLUMNS, DOC_JOINS},
};
use crate::{
    persistence::error::map_sqlx_error, postgres::query::Where, repositories::catalog::count,
};

/// Một lần điều chỉnh cần ghi.
#[derive(Debug, Clone)]
pub(crate) struct NewCostAdjustment {
    pub lot_id: Uuid,
    pub invoice_id: Uuid,
    /// Lượng nhập của lô (đơn vị chính) — mẫu số của chênh lệch / đơn vị.
    pub lot_qty_base: Decimal,
    /// Tổng chênh lệch của lô (VND).
    pub amount_vnd: Decimal,
    /// Dòng đảo: (điều chỉnh gốc, chênh lệch / đơn vị bắt buộc = −của gốc).
    pub reverses: Option<(Uuid, Decimal)>,
}

fn round2(v: Decimal) -> Decimal {
    v.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// Ghi một điều chỉnh: khoá lô `FOR UPDATE` → khoá tồn còn > 0 của lô `FOR UPDATE` → dòng
/// `lot_cost_adjustments` → bút toán `COST_ADJUSTMENT` (chỉ giá trị) cho mỗi vị trí còn tồn có
/// giá trị khác 0 → đổi giá vốn lô. Chênh lệch bằng 0 thì không ghi gì (`None`).
///
/// Bộ ghi sổ khoá lô `FOR SHARE` lúc chụp giá: không bút toán nào chen giữa lúc đổi giá.
pub(crate) async fn apply_cost_adjustment(
    conn: &mut PgConnection,
    adj: &NewCostAdjustment,
    user_id: Uuid,
    notes: &str,
) -> Result<Option<Uuid>, RepoError> {
    if adj.amount_vnd.is_zero() {
        return Ok(None);
    }
    let (item_id, old_cost): (Uuid, Decimal) =
        sqlx::query_as("SELECT item_id, unit_cost_vnd FROM lots WHERE id = $1 FOR UPDATE")
            .bind(adj.lot_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    let delta = match adj.reverses {
        Some((_, forced)) => forced,
        None => domain::entities::vendor_invoice::unit_cost_delta(adj.amount_vnd, adj.lot_qty_base),
    };
    let bins: Vec<(Uuid, Decimal)> = sqlx::query_as(
        "SELECT storage_bin_id, qty_base FROM stock_balances \
         WHERE lot_id = $1 AND qty_base > 0 ORDER BY storage_bin_id FOR UPDATE",
    )
    .bind(adj.lot_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let remaining_qty: Decimal = bins.iter().map(|(_, q)| *q).sum();
    let values: Vec<(Uuid, Decimal)> = bins
        .iter()
        .map(|(bin, q)| (*bin, round2(*q * delta)))
        .filter(|(_, v)| !v.is_zero())
        .collect();
    let remaining_value: Decimal = values.iter().map(|(_, v)| *v).sum();
    let new_cost = old_cost + delta;

    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO lot_cost_adjustments (lot_id, item_id, invoice_id, reverses_adjustment_id, \
         lot_qty_base, amount_vnd, unit_cost_delta_vnd, old_unit_cost_vnd, new_unit_cost_vnd, \
         remaining_qty_base, remaining_value_vnd, consumed_qty_base, consumed_value_vnd, \
         created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) RETURNING id",
    )
    .bind(adj.lot_id)
    .bind(item_id)
    .bind(adj.invoice_id)
    .bind(adj.reverses.map(|(id, _)| id))
    .bind(adj.lot_qty_base)
    .bind(adj.amount_vnd)
    .bind(delta)
    .bind(old_cost)
    .bind(new_cost)
    .bind(remaining_qty)
    .bind(remaining_value)
    .bind(adj.lot_qty_base - remaining_qty)
    .bind(adj.amount_vnd - remaining_value)
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;

    if !values.is_empty() {
        let bin_ids: Vec<Uuid> = values.iter().map(|(b, _)| *b).collect();
        let amounts: Vec<Decimal> = values.iter().map(|(_, v)| *v).collect();
        sqlx::query(
            "INSERT INTO inventory_movements (movement_type, movement_at, item_id, lot_id, \
             storage_bin_id, qty_base, unit_cost_vnd, value_vnd, created_by, cost_adjustment_id, \
             notes) \
             SELECT 'COST_ADJUSTMENT', now(), $1, $2, t.bin_id, 0, $3, t.value_vnd, $4, $5, $6 \
             FROM UNNEST($7::UUID[], $8::NUMERIC[]) WITH ORDINALITY AS t (bin_id, value_vnd, ord) \
             ORDER BY t.ord",
        )
        .bind(item_id)
        .bind(adj.lot_id)
        .bind(new_cost)
        .bind(user_id)
        .bind(id)
        .bind(notes)
        .bind(&bin_ids)
        .bind(&amounts)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    }
    sqlx::query("UPDATE lots SET unit_cost_vnd = $2 WHERE id = $1")
        .bind(adj.lot_id)
        .bind(new_cost)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(id))
}

// ---------------------------------------------------------------- tra cứu

#[derive(Clone)]
pub struct PgLotCostRepo {
    pool: PgPool,
}

impl PgLotCostRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

static SELECT_ADJUSTMENT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT a.id, a.reverses_adjustment_id, a.adjusted_at, a.lot_qty_base, a.amount_vnd, \
         a.unit_cost_delta_vnd, a.old_unit_cost_vnd, a.new_unit_cost_vnd, \
         a.remaining_qty_base, a.remaining_value_vnd, a.consumed_qty_base, \
         a.consumed_value_vnd, \
         inv.id AS invoice_id, inv.invoice_number, inv.series, inv.number, \
         v.id AS vendor_id, v.code AS vendor_code, v.name AS vendor_name, \
         v.is_active AS vendor_is_active, \
         cu.id AS created_by_id, cu.username AS created_by_username, \
         cu.email AS created_by_email, \
         {LOT_SUMMARY_COLUMNS}, {ITEM_COLUMNS} \
         FROM lot_cost_adjustments a \
         JOIN lots l ON l.id = a.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = a.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN vendor_invoices inv ON inv.id = a.invoice_id \
         JOIN vendors v ON v.id = inv.vendor_id \
         JOIN users cu ON cu.id = a.created_by"
    )
});

/// Chứng từ đã lấy hàng ra khỏi lô `$1` trước điều chỉnh `$2` (uuidv7: id nhỏ hơn = ghi trước),
/// ròng sau bút toán đảo. Bỏ bút toán nhập lô (nhận, tồn đầu, nhập thành phẩm), chuyển kho
/// (không đổi tồn của lô) và điều chỉnh giá.
static SELECT_CONSUMPTION: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT t.doc_kind, t.doc_id, t.doc_number, t.movement_type, t.issue_type, \
         t.po_id, t.po_number, t.po_batch_no, -sum(t.qty_base) AS qty_base \
         FROM (SELECT {DOC_COLUMNS}, m.movement_type, m.qty_base, m.movement_at, \
               si.issue_type, po.id AS po_id, po.order_number AS po_number, \
               po.batch_no AS po_batch_no \
               FROM inventory_movements m {DOC_JOINS} \
               LEFT JOIN production_orders po ON po.id = si.production_order_id \
               WHERE m.lot_id = $1 AND m.id < $2 \
                 AND m.movement_type NOT IN ('RECEIPT', 'OPENING', 'PRODUCTION_IN', \
                     'TRANSFER_IN', 'TRANSFER_OUT', 'COST_ADJUSTMENT')) t \
         GROUP BY t.doc_kind, t.doc_id, t.doc_number, t.movement_type, t.issue_type, t.po_id, \
                  t.po_number, t.po_batch_no \
         HAVING sum(t.qty_base) <> 0 \
         ORDER BY min(t.movement_at), t.doc_number"
    )
});

#[derive(sqlx::FromRow)]
struct AdjustmentRow {
    id: Uuid,
    reverses_adjustment_id: Option<Uuid>,
    adjusted_at: DateTime<Utc>,
    lot_qty_base: Decimal,
    amount_vnd: Decimal,
    unit_cost_delta_vnd: Decimal,
    old_unit_cost_vnd: Decimal,
    new_unit_cost_vnd: Decimal,
    remaining_qty_base: Decimal,
    remaining_value_vnd: Decimal,
    consumed_qty_base: Decimal,
    consumed_value_vnd: Decimal,
    invoice_id: Uuid,
    invoice_number: String,
    series: Option<String>,
    number: String,
    vendor_id: Uuid,
    vendor_code: String,
    vendor_name: String,
    vendor_is_active: bool,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<AdjustmentRow> for LotCostAdjustmentRecord {
    type Error = DomainError;
    fn try_from(r: AdjustmentRow) -> Result<Self, Self::Error> {
        Ok(LotCostAdjustmentRecord {
            id: r.id,
            lot: r.lot.try_into()?,
            item: r.item.try_into()?,
            invoice: CostInvoiceRef {
                id: r.invoice_id,
                invoice_number: r.invoice_number,
                vendor: VendorRef {
                    id: r.vendor_id,
                    code: r.vendor_code,
                    name: r.vendor_name,
                    is_active: r.vendor_is_active,
                },
                series: r.series,
                number: r.number,
            },
            reverses_adjustment_id: r.reverses_adjustment_id,
            adjusted_at: r.adjusted_at,
            lot_qty_base: r.lot_qty_base,
            amount_vnd: r.amount_vnd,
            unit_cost_delta_vnd: r.unit_cost_delta_vnd,
            old_unit_cost_vnd: r.old_unit_cost_vnd,
            new_unit_cost_vnd: r.new_unit_cost_vnd,
            remaining_qty_base: r.remaining_qty_base,
            remaining_value_vnd: r.remaining_value_vnd,
            consumed_qty_base: r.consumed_qty_base,
            consumed_value_vnd: r.consumed_value_vnd,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
        })
    }
}

#[derive(sqlx::FromRow)]
struct ConsumptionRow {
    doc_kind: String,
    doc_id: Uuid,
    doc_number: String,
    movement_type: String,
    issue_type: Option<String>,
    po_id: Option<Uuid>,
    po_number: Option<String>,
    po_batch_no: Option<String>,
    qty_base: Decimal,
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &LotCostFilter) {
    let mut cond = Where::default();
    if let Some(lot_id) = f.lot_id {
        cond.next(qb).push("a.lot_id = ").push_bind(lot_id);
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("a.item_id = ").push_bind(item_id);
    }
    if let Some(invoice_id) = f.invoice_id {
        cond.next(qb).push("a.invoice_id = ").push_bind(invoice_id);
    }
    if let Some(vendor_id) = f.vendor_id {
        cond.next(qb).push("inv.vendor_id = ").push_bind(vendor_id);
    }
    if let Some(from) = f.date_from {
        cond.next(qb)
            .push("(a.adjusted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE >= ")
            .push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb)
            .push("(a.adjusted_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE <= ")
            .push_bind(to);
    }
}

impl LotCostRepo for PgLotCostRepo {
    async fn list(
        &self,
        filter: &LotCostFilter,
        page: PageRequest,
    ) -> Result<Paged<LotCostAdjustmentRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(
            "SELECT count(*) FROM lot_cost_adjustments a \
             JOIN vendor_invoices inv ON inv.id = a.invoice_id",
        );
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let mut rows = QueryBuilder::<Postgres>::new(SELECT_ADJUSTMENT.as_str());
        push_filters(&mut rows, filter);
        rows.push(" ORDER BY a.adjusted_at DESC, a.id DESC LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<AdjustmentRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(LotCostAdjustmentRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<LotCostAdjustmentDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let mut qb = QueryBuilder::<Postgres>::new(SELECT_ADJUSTMENT.as_str());
        qb.push(" WHERE a.id = ").push_bind(id);
        let row: Option<AdjustmentRow> = qb
            .build_query_as()
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let adjustment = LotCostAdjustmentRecord::try_from(row)?;
        let rows: Vec<ConsumptionRow> = sqlx::query_as(SELECT_CONSUMPTION.as_str())
            .bind(adjustment.lot.id)
            .bind(id)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let delta = adjustment.unit_cost_delta_vnd;
        let consumption = rows
            .into_iter()
            .map(|r| {
                Ok::<_, DomainError>(CostConsumption {
                    document: StockDocRef {
                        kind: StockDocKind::from_str(&r.doc_kind)?,
                        id: r.doc_id,
                        number: r.doc_number,
                    },
                    movement_type: MovementType::from_str(&r.movement_type)?,
                    issue_type: r
                        .issue_type
                        .as_deref()
                        .map(IssueType::from_str)
                        .transpose()?,
                    production_order: match (r.po_id, r.po_number, r.po_batch_no) {
                        (Some(id), Some(order_number), Some(batch_no)) => {
                            Some(ProductionOrderRef {
                                id,
                                order_number,
                                batch_no,
                            })
                        }
                        _ => None,
                    },
                    value_vnd: round2(r.qty_base * delta),
                    qty_base: r.qty_base,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Some(LotCostAdjustmentDetail {
            adjustment,
            consumption,
        }))
    }
}
