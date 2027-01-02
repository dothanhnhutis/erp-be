use std::{collections::HashMap, str::FromStr};

use domain::{
    entities::{
        package::package_code,
        stock::{LotStatus, MovementType, StockShortfall},
        warehouse::{BinType, ZoneType},
    },
    repositories::RepoError,
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, Postgres, QueryBuilder, Transaction,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use crate::{persistence::error::map_sqlx_error, postgres::doc_number::next_document_number};

const LOT_DOC_TYPE: &str = "LOT";

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    OpeningLine,
    GrLine,
    TransferLine,
    IssueLine,
    AdjustmentLine,
    CountLine,
    ProductionReceipt,
    ProductionReturnLine,
    CustomerReturnLine,
}

impl Source {
    fn column(self) -> &'static str {
        match self {
            Source::OpeningLine => "opening_line_id",
            Source::GrLine => "gr_line_id",
            Source::TransferLine => "transfer_line_id",
            Source::IssueLine => "issue_line_id",
            Source::AdjustmentLine => "adjustment_line_id",
            Source::CountLine => "count_line_id",
            Source::ProductionReceipt => "production_receipt_id",
            Source::ProductionReturnLine => "production_return_line_id",
            Source::CustomerReturnLine => "customer_return_line_id",
        }
    }

    fn lines(self) -> (&'static str, &'static str) {
        match self {
            Source::OpeningLine => ("stock_opening_lines", "opening_id"),
            Source::GrLine => ("goods_receipt_lines", "gr_id"),
            Source::TransferLine => ("stock_transfer_lines", "transfer_id"),
            Source::IssueLine => ("stock_issue_lines", "issue_id"),
            Source::AdjustmentLine => ("stock_adjustment_lines", "adjustment_id"),
            Source::CountLine => ("stock_count_lines", "count_id"),
            Source::ProductionReceipt => ("production_receipts", "id"),
            Source::ProductionReturnLine => ("production_return_lines", "return_id"),
            Source::CustomerReturnLine => ("customer_return_lines", "return_id"),
        }
    }
}

pub(crate) async fn vn_day_start(
    conn: &mut PgConnection,
    date: NaiveDate,
) -> Result<DateTime<Utc>, RepoError> {
    sqlx::query_scalar("SELECT ($1::DATE)::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh'")
        .bind(date)
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)
}

#[derive(Debug, Clone)]
pub(crate) struct LockedBin {
    pub path: String,
    pub bin_type: BinType,
    pub zone_type: ZoneType,
    pub usable: bool,
    pub counting: bool,
}

const LOCK_BINS: &str = r#"
    SELECT sb.id, lo.code || '/' || z.code || '/' || sb.code AS path, sb.bin_type, z.zone_type,
           sb.is_active AND z.is_active AND lo.is_active AS usable,
           EXISTS (SELECT 1 FROM stock_counts sc
                   WHERE sc.status = 'COUNTING' AND sc.location_id = z.location_id
                     AND (sc.zone_id IS NULL OR sc.zone_id = z.id)
                     AND (sc.storage_bin_id IS NULL OR sc.storage_bin_id = sb.id)) AS counting
    FROM storage_bins sb
    JOIN warehouse_zones z ON z.id = sb.zone_id
    JOIN locations lo ON lo.id = z.location_id
    WHERE sb.id = ANY($1)
    ORDER BY sb.id
    FOR SHARE OF sb, z, lo
"#;

pub(crate) async fn lock_bins(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, LockedBin>, RepoError> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let rows: Vec<(Uuid, String, String, String, bool, bool)> = sqlx::query_as(LOCK_BINS)
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    rows.into_iter()
        .map(|(id, path, bin_type, zone_type, usable, counting)| {
            Ok((
                id,
                LockedBin {
                    path,
                    bin_type: BinType::from_str(&bin_type)?,
                    zone_type: ZoneType::from_str(&zone_type)?,
                    usable,
                    counting,
                },
            ))
        })
        .collect::<Result<_, domain::errors::DomainError>>()
        .map_err(RepoError::from)
}

#[derive(Debug, Clone)]
pub(crate) struct NewLot<'a> {
    pub item_id: Uuid,
    pub lot_code: Option<&'a str>,
    pub vendor_lot_id: Option<Uuid>,
    pub status: LotStatus,
    pub unit_cost_vnd: Decimal,
    pub received_at: DateTime<Utc>,
    pub qc_by: Uuid,
    pub qc_notes: Option<&'a str>,
    pub created_note: &'a str,
    pub mfg_date: Option<NaiveDate>,
    pub expiry_date: Option<NaiveDate>,
    pub production_order_id: Option<Uuid>,
}

const INSERT_LOT: &str = r#"
    INSERT INTO lots (lot_code, item_id, vendor_lot_id, status, unit_cost_vnd, received_at,
                      released_at, released_by, rejected_at, rejected_by, qc_notes,
                      mfg_date, expiry_date, production_order_id, release_basis)
    VALUES ($1, $2, $3, $4::VARCHAR, $5, $6,
            CASE WHEN $4::VARCHAR = 'RELEASED' THEN now() END,
            CASE WHEN $4::VARCHAR = 'RELEASED' THEN $7::UUID END,
            CASE WHEN $4::VARCHAR = 'REJECTED' THEN now() END,
            CASE WHEN $4::VARCHAR = 'REJECTED' THEN $7::UUID END,
            $8, $9, $10, $11,
            CASE WHEN $4::VARCHAR = 'RELEASED' THEN 'WAREHOUSE' END)
    RETURNING id
"#;

pub(crate) async fn record_status_event(
    conn: &mut PgConnection,
    lot_id: Uuid,
    from: Option<LotStatus>,
    to: LotStatus,
    notes: Option<&str>,
    user_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query(
        "INSERT INTO lot_status_events (lot_id, from_status, to_status, notes, created_by) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(lot_id)
    .bind(from.map(LotStatus::as_str))
    .bind(to.as_str())
    .bind(notes)
    .bind(user_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) async fn create_lot(
    tx: &mut Transaction<'_, Postgres>,
    lot: &NewLot<'_>,
) -> Result<(Uuid, String), RepoError> {
    let lot_code = match lot.lot_code {
        Some(code) => code.to_owned(),
        None => next_document_number(tx, LOT_DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?,
    };
    let id = sqlx::query_scalar(INSERT_LOT)
        .bind(&lot_code)
        .bind(lot.item_id)
        .bind(lot.vendor_lot_id)
        .bind(lot.status.as_str())
        .bind(lot.unit_cost_vnd)
        .bind(lot.received_at)
        .bind(lot.qc_by)
        .bind(lot.qc_notes)
        .bind(lot.mfg_date)
        .bind(lot.expiry_date)
        .bind(lot.production_order_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    record_status_event(tx, id, None, lot.status, Some(lot.created_note), lot.qc_by).await?;
    Ok((id, lot_code))
}

pub(crate) async fn create_packages(
    conn: &mut PgConnection,
    lot_id: Uuid,
    line: Option<(Source, Uuid)>,
    parts: &[Decimal],
    user_id: Uuid,
) -> Result<(), RepoError> {
    if parts.is_empty() {
        return Ok(());
    }
    let (lot_code, next): (String, i32) = sqlx::query_as(
        "SELECT l.lot_code, COALESCE((SELECT max(p.seq_no) FROM packages p \
         WHERE p.lot_id = l.id), 0) + 1 FROM lots l WHERE l.id = $1",
    )
    .bind(lot_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let seqs: Vec<i32> = (next..).take(parts.len()).collect();
    let codes: Vec<String> = seqs.iter().map(|s| package_code(&lot_code, *s)).collect();
    let (gr_line, opening_line, receipt) = match line {
        Some((Source::GrLine, id)) => (Some(id), None, None),
        Some((Source::OpeningLine, id)) => (None, Some(id), None),
        Some((Source::ProductionReceipt, id)) => (None, None, Some(id)),
        _ => (None, None, None),
    };
    sqlx::query(
        "INSERT INTO packages (package_code, lot_id, item_id, seq_no, qty_base, gr_line_id, \
         opening_line_id, created_by, production_receipt_id) \
         SELECT t.code, l.id, l.item_id, t.seq, t.qty, $5, $6, $7, $8 \
         FROM UNNEST($2::VARCHAR[], $3::INT[], $4::NUMERIC[]) AS t (code, seq, qty) \
         JOIN lots l ON l.id = $1",
    )
    .bind(lot_id)
    .bind(&codes)
    .bind(&seqs)
    .bind(parts)
    .bind(gr_line)
    .bind(opening_line)
    .bind(user_id)
    .bind(receipt)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) async fn void_packages(
    conn: &mut PgConnection,
    source: Source,
    doc_id: Uuid,
    user_id: Uuid,
    reason: &str,
) -> Result<u64, RepoError> {
    let (lines, doc) = source.lines();
    let mut qb = QueryBuilder::<Postgres>::new(
        "UPDATE packages SET status = 'VOID', voided_at = now(), voided_by = ",
    );
    qb.push_bind(user_id)
        .push(", void_reason = ")
        .push_bind(reason)
        .push(" WHERE status = 'ACTIVE' AND lot_id IN (SELECT lot_id FROM ")
        .push(lines)
        .push(" WHERE ")
        .push(doc)
        .push(" = ")
        .push_bind(doc_id)
        .push(" AND lot_id IS NOT NULL)");
    Ok(qb
        .build()
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected())
}

#[derive(Debug, Clone)]
pub(crate) struct NewMovement {
    pub movement_type: MovementType,
    pub lot_id: Uuid,
    pub bin_id: Uuid,
    pub qty_base: Decimal,
    pub source_line_id: Uuid,
}

pub(crate) async fn post_movements(
    conn: &mut PgConnection,
    source: Source,
    at: DateTime<Utc>,
    user_id: Uuid,
    moves: &[NewMovement],
) -> Result<(), RepoError> {
    if moves.is_empty() {
        return Ok(());
    }
    lock_lot_costs(conn, moves.iter().map(|m| m.lot_id).collect()).await?;

    let types: Vec<&str> = moves.iter().map(|m| m.movement_type.as_str()).collect();
    let lots: Vec<Uuid> = moves.iter().map(|m| m.lot_id).collect();
    let bins: Vec<Uuid> = moves.iter().map(|m| m.bin_id).collect();
    let qtys: Vec<Decimal> = moves.iter().map(|m| m.qty_base).collect();
    let lines: Vec<Uuid> = moves.iter().map(|m| m.source_line_id).collect();

    let mut qb = QueryBuilder::<Postgres>::new(
        "INSERT INTO inventory_movements (movement_type, movement_at, item_id, lot_id, \
         storage_bin_id, qty_base, unit_cost_vnd, created_by, ",
    );
    qb.push(source.column()).push(
        ") SELECT t.movement_type, $1, l.item_id, t.lot_id, t.bin_id, t.qty_base, \
             l.unit_cost_vnd, $2, t.line_id \
             FROM UNNEST($3::VARCHAR[], $4::UUID[], $5::UUID[], $6::NUMERIC[], $7::UUID[]) \
             WITH ORDINALITY AS t (movement_type, lot_id, bin_id, qty_base, line_id, ord) \
             JOIN lots l ON l.id = t.lot_id ORDER BY t.ord",
    );
    let inserted = qb
        .build()
        .bind(at)
        .bind(user_id)
        .bind(&types)
        .bind(&lots)
        .bind(&bins)
        .bind(&qtys)
        .bind(&lines)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .rows_affected();
    if inserted != moves.len() as u64 {
        return Err(RepoError::Unexpected(
            format!(
                "ghi {inserted}/{} bút toán: có lô không tồn tại",
                moves.len()
            )
            .into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reversal {
    Done(u64),
    BinsCounting(Vec<String>),
    Shortfall(Vec<StockShortfall>),
}

fn open_movements(qb: &mut QueryBuilder<Postgres>, source: Source, doc_id: Uuid) {
    let (lines, doc) = source.lines();
    qb.push(" FROM inventory_movements m WHERE m.")
        .push(source.column())
        .push(" IN (SELECT id FROM ")
        .push(lines)
        .push(" WHERE ")
        .push(doc)
        .push(" = ")
        .push_bind(doc_id)
        .push(
            ") AND m.reverses_movement_id IS NULL AND m.corrects_movement_id IS NULL AND NOT EXISTS \
             (SELECT 1 FROM inventory_movements r WHERE r.reverses_movement_id = m.id)",
        );
}

const LOCK_BALANCES: &str = r#"
    SELECT sbal.lot_id, sbal.storage_bin_id, sbal.qty_base - sbal.reserved_qty_base
    FROM stock_balances sbal
    WHERE (sbal.lot_id, sbal.storage_bin_id) IN (SELECT * FROM UNNEST($1::UUID[], $2::UUID[]))
    ORDER BY sbal.lot_id, sbal.storage_bin_id
    FOR UPDATE
"#;

const SHORTFALL_NAMES: &str = r#"
    SELECT t.lot_id, t.bin_id, i.code, l.lot_code, lo.code || '/' || z.code || '/' || sb.code
    FROM UNNEST($1::UUID[], $2::UUID[]) AS t (lot_id, bin_id)
    JOIN lots l ON l.id = t.lot_id
    JOIN items i ON i.id = l.item_id
    JOIN storage_bins sb ON sb.id = t.bin_id
    JOIN warehouse_zones z ON z.id = sb.zone_id
    JOIN locations lo ON lo.id = z.location_id
"#;

const CORRECT_REVERSED_COST: &str = r#"
    INSERT INTO inventory_movements (movement_type, movement_at, item_id, lot_id,
        storage_bin_id, qty_base, unit_cost_vnd, value_vnd, opening_line_id, gr_line_id,
        transfer_line_id, issue_line_id, count_line_id, adjustment_line_id,
        production_receipt_id, production_return_line_id, customer_return_line_id,
        corrects_movement_id, created_by, notes)
    SELECT 'COST_ADJUSTMENT', m.movement_at, m.item_id, m.lot_id, m.storage_bin_id, 0,
        l.unit_cost_vnd, round(m.qty_base * (l.unit_cost_vnd - m.unit_cost_vnd), 2),
        m.opening_line_id, m.gr_line_id, m.transfer_line_id, m.issue_line_id, m.count_line_id,
        m.adjustment_line_id, m.production_receipt_id, m.production_return_line_id,
        m.customer_return_line_id, m.id, m.created_by, m.notes
    FROM inventory_movements m JOIN lots l ON l.id = m.lot_id
    WHERE m.id = ANY($1)
      AND round(m.qty_base * (l.unit_cost_vnd - m.unit_cost_vnd), 2) <> 0
    ORDER BY m.id
"#;

async fn lock_lot_costs(conn: &mut PgConnection, mut lot_ids: Vec<Uuid>) -> Result<(), RepoError> {
    lot_ids.sort_unstable();
    lot_ids.dedup();
    sqlx::query("SELECT id FROM lots WHERE id = ANY($1) ORDER BY id FOR SHARE")
        .bind(&lot_ids)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) async fn reverse_source(
    conn: &mut PgConnection,
    source: Source,
    doc_id: Uuid,
    user_id: Uuid,
    notes: &str,
) -> Result<Reversal, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new("SELECT m.lot_id, m.storage_bin_id, m.qty_base");
    open_movements(&mut qb, source, doc_id);
    let open: Vec<(Uuid, Uuid, Decimal)> = qb
        .build_query_as()
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    if open.is_empty() {
        return Ok(Reversal::Done(0));
    }

    let lot_ids: Vec<Uuid> = open.iter().map(|(lot, _, _)| *lot).collect();
    lock_lot_costs(conn, lot_ids).await?;
    let bin_ids: Vec<Uuid> = open.iter().map(|(_, bin, _)| *bin).collect();
    let bins = lock_bins(conn, &bin_ids).await?;
    let mut counting: Vec<String> = bins
        .values()
        .filter(|b| b.counting)
        .map(|b| b.path.clone())
        .collect();
    if !counting.is_empty() {
        counting.sort();
        return Ok(Reversal::BinsCounting(counting));
    }

    let mut delta: HashMap<(Uuid, Uuid), Decimal> = HashMap::new();
    for (lot, bin, qty) in &open {
        *delta.entry((*lot, *bin)).or_default() -= *qty;
    }
    let short = check_shortfalls(conn, &delta).await?;
    if !short.is_empty() {
        return Ok(Reversal::Shortfall(short));
    }

    let mut qb = QueryBuilder::<Postgres>::new(
        "INSERT INTO inventory_movements (movement_type, movement_at, item_id, lot_id, \
         storage_bin_id, qty_base, unit_cost_vnd, opening_line_id, gr_line_id, transfer_line_id, \
         issue_line_id, count_line_id, adjustment_line_id, production_receipt_id, \
         production_return_line_id, customer_return_line_id, reverses_movement_id, created_by, \
         notes) \
         SELECT m.movement_type, now(), m.item_id, m.lot_id, m.storage_bin_id, -m.qty_base, \
         m.unit_cost_vnd, m.opening_line_id, m.gr_line_id, m.transfer_line_id, m.issue_line_id, \
         m.count_line_id, m.adjustment_line_id, m.production_receipt_id, \
         m.production_return_line_id, m.customer_return_line_id, m.id, ",
    );
    qb.push_bind(user_id).push(", ").push_bind(notes);
    open_movements(&mut qb, source, doc_id);
    qb.push(" ORDER BY m.qty_base < 0 DESC, m.id RETURNING id");
    let reversed: Vec<Uuid> = qb
        .build_query_scalar()
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    sqlx::query(CORRECT_REVERSED_COST)
        .bind(&reversed)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Reversal::Done(reversed.len() as u64))
}

pub(crate) async fn check_shortfalls(
    conn: &mut PgConnection,
    delta: &HashMap<(Uuid, Uuid), Decimal>,
) -> Result<Vec<StockShortfall>, RepoError> {
    let mut keys: Vec<(Uuid, Uuid)> = delta.keys().copied().collect();
    keys.sort_unstable();
    let (lots, bins): (Vec<Uuid>, Vec<Uuid>) = keys.iter().copied().unzip();
    let balances: HashMap<(Uuid, Uuid), Decimal> = sqlx::query_as(LOCK_BALANCES)
        .bind(&lots)
        .bind(&bins)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .map(|(lot, bin, qty): (Uuid, Uuid, Decimal)| ((lot, bin), qty))
        .collect();
    let short: Vec<((Uuid, Uuid), Decimal, Decimal)> = keys
        .iter()
        .filter_map(|key| {
            let available = balances.get(key).copied().unwrap_or_default();
            let change = delta[key];
            (available + change < Decimal::ZERO).then_some((*key, -change, available))
        })
        .collect();
    if short.is_empty() {
        return Ok(Vec::new());
    }
    shortfalls(conn, short).await
}

pub(crate) async fn lock_balances(
    conn: &mut PgConnection,
    keys: impl IntoIterator<Item = (Uuid, Uuid)>,
) -> Result<(), RepoError> {
    let mut keys: Vec<(Uuid, Uuid)> = keys.into_iter().collect();
    keys.sort_unstable();
    keys.dedup();
    let (lots, bins): (Vec<Uuid>, Vec<Uuid>) = keys.into_iter().unzip();
    sqlx::query(LOCK_BALANCES)
        .bind(&lots)
        .bind(&bins)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) async fn consume_reservations(
    conn: &mut PgConnection,
    order_id: Uuid,
    delta: &HashMap<(Uuid, Uuid), Decimal>,
) -> Result<(), RepoError> {
    let mut rows: Vec<((Uuid, Uuid), Decimal)> = delta
        .iter()
        .filter(|(_, q)| **q < Decimal::ZERO)
        .map(|(k, q)| (*k, -*q))
        .collect();
    rows.sort_unstable_by_key(|(k, _)| *k);
    let lots: Vec<Uuid> = rows.iter().map(|((l, _), _)| *l).collect();
    let bins: Vec<Uuid> = rows.iter().map(|((_, b), _)| *b).collect();
    let qtys: Vec<Decimal> = rows.iter().map(|(_, q)| *q).collect();
    sqlx::query(
        "UPDATE stock_reservations r \
         SET qty_base = GREATEST(r.qty_base - t.qty, 0), \
             weighed_qty_base = LEAST(r.weighed_qty_base, GREATEST(r.qty_base - t.qty, 0)), \
             status = CASE WHEN r.qty_base > t.qty THEN 'ACTIVE' ELSE 'CONSUMED' END \
         FROM UNNEST($2::UUID[], $3::UUID[], $4::NUMERIC[]) AS t (lot_id, bin_id, qty) \
         WHERE r.production_order_id = $1 AND r.status = 'ACTIVE' \
           AND r.lot_id = t.lot_id AND r.storage_bin_id = t.bin_id",
    )
    .bind(order_id)
    .bind(&lots)
    .bind(&bins)
    .bind(&qtys)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

async fn shortfalls(
    conn: &mut PgConnection,
    short: Vec<((Uuid, Uuid), Decimal, Decimal)>,
) -> Result<Vec<StockShortfall>, RepoError> {
    let (lots, bins): (Vec<Uuid>, Vec<Uuid>) = short.iter().map(|(key, _, _)| *key).unzip();
    let names: HashMap<(Uuid, Uuid), (String, String, String)> = sqlx::query_as(SHORTFALL_NAMES)
        .bind(&lots)
        .bind(&bins)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?
        .into_iter()
        .map(
            |(lot, bin, item, lot_code, path): (Uuid, Uuid, String, String, String)| {
                ((lot, bin), (item, lot_code, path))
            },
        )
        .collect();
    let mut out: Vec<StockShortfall> = short
        .into_iter()
        .map(|(key, needed, available)| {
            let (item_code, lot_code, bin_path) = names.get(&key).cloned().unwrap_or_default();
            StockShortfall {
                item_code,
                lot_code,
                bin_path,
                needed_qty_base: needed.normalize(),
                available_qty_base: available.normalize(),
            }
        })
        .collect();
    out.sort_by(|a, b| {
        (&a.item_code, &a.lot_code, &a.bin_path).cmp(&(&b.item_code, &b.lot_code, &b.bin_path))
    });
    Ok(out)
}
