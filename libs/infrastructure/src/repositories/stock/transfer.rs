//! Phiếu chuyển kho: nháp + dòng, ghi sổ (`TRANSFER_OUT` + `TRANSFER_IN` cùng giá vốn), huỷ (đảo).
//!
//! Alias riêng: `t` = stock_transfers, `tl` = stock_transfer_lines. Kiểm tra dòng chạy theo lô
//! (một câu cho mọi dòng). Thứ tự khoá lúc ghi sổ theo [`ledger`](super::ledger): đầu phiếu →
//! vị trí → lô (`FOR SHARE`, chặn QC đổi trạng thái xen giữa) → tồn.

use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        item::ItemType,
        purchase_order::UserRef,
        stock::{LotStatus, MovementType, StockDocStatus, transfer_bin_allowed},
        stock_transfer::{StockTransferDetail, StockTransferLineRecord, StockTransferRecord},
    },
    errors::DomainError,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock_transfer::{
            NewStockTransfer, NewTransferLine, StockTransferFilter, StockTransferPatch,
            StockTransferRepo, StockTransferSort, TransferLinePatch, TransferLineRejection,
            TransferWrite,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use super::{
    ITEM_COLUMNS, ItemCols, LOT_SUMMARY_COLUMNS, LotSummaryCols, fetch_bins,
    ledger::{
        NewMovement, Reversal, Source, check_shortfalls, lock_bins, post_movements, reverse_source,
    },
    user_ref,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::catalog::{
        count,
        item::{ResolvedUnit, UnitRejection, resolve_unit},
    },
};

/// Loại chứng từ trong `document_number_counters`.
const DOC_TYPE: &str = "ST";
const SOURCE: Source = Source::TransferLine;

#[derive(Clone)]
pub struct PgStockTransferRepo {
    pool: PgPool,
}

impl PgStockTransferRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Đầu phiếu + người tạo / ghi sổ / huỷ + số dòng. Ghép thêm WHERE / ORDER BY.
const SELECT_TRANSFER: &str = "SELECT t.id, t.transfer_number, t.transferred_at, t.reason, \
     t.notes, t.status, t.posted_at, t.cancelled_at, t.cancel_reason, t.created_at, t.updated_at, \
     (SELECT count(*) FROM stock_transfer_lines x WHERE x.transfer_id = t.id) AS line_count, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM stock_transfers t \
     JOIN users cu ON cu.id = t.created_by \
     LEFT JOIN users pu ON pu.id = t.posted_by \
     LEFT JOIN users xu ON xu.id = t.cancelled_by";

/// Dòng + hàng + lô rút gọn; vị trí đi / đến đọc riêng ([`fetch_bins`]).
static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT tl.id, tl.transfer_id, tl.line_no, tl.from_bin_id, tl.to_bin_id, tl.uom_id, \
         tl.uom_code, tl.uom_name, tl.conversion_factor, tl.qty, tl.qty_base, tl.notes, \
         tl.created_at, tl.updated_at, {LOT_SUMMARY_COLUMNS}, {ITEM_COLUMNS} \
         FROM stock_transfer_lines tl \
         JOIN lots l ON l.id = tl.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
         JOIN items i ON i.id = tl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE tl.transfer_id = $1 \
         ORDER BY tl.line_no"
    )
});

const INSERT_LINE: &str = r#"
    INSERT INTO stock_transfer_lines
        (transfer_id, line_no, item_id, lot_id, from_bin_id, to_bin_id, uom_id, uom_code,
         uom_name, conversion_factor, qty, notes)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
"#;

/// Đổi đơn vị thì đổi cả bản chụp (`$5`–`$8` cùng có hoặc cùng NULL). `$10` = có đổi ghi chú
/// không (giá trị NULL = xoá).
const UPDATE_LINE: &str = r#"
    UPDATE stock_transfer_lines
    SET from_bin_id = COALESCE($3::UUID, from_bin_id),
        to_bin_id = COALESCE($4::UUID, to_bin_id),
        uom_id = COALESCE($5::UUID, uom_id),
        uom_code = COALESCE($6::VARCHAR, uom_code),
        uom_name = COALESCE($7::VARCHAR, uom_name),
        conversion_factor = COALESCE($8::NUMERIC, conversion_factor),
        qty = COALESCE($9::NUMERIC, qty),
        notes = CASE WHEN $10::BOOLEAN THEN $11::TEXT ELSE notes END
    WHERE id = $2 AND transfer_id = $1
"#;

/// Lô của các dòng (+ hàng). `FOR SHARE` khi ghi sổ: QC (khoá lô `FOR UPDATE`) không đổi trạng
/// thái lô giữa lúc kiểm vị trí đến và lúc commit.
const SELECT_LOTS: &str = "SELECT l.id, l.item_id, l.status, l.received_at, i.item_type, \
     i.base_uom_id FROM lots l JOIN items i ON i.id = l.item_id WHERE l.id = ANY($1)";
static SELECT_LOTS_LOCKED: LazyLock<String> =
    LazyLock::new(|| format!("{SELECT_LOTS} ORDER BY l.id FOR SHARE OF l"));

#[derive(sqlx::FromRow)]
struct TransferRow {
    id: Uuid,
    transfer_number: String,
    transferred_at: DateTime<Utc>,
    reason: Option<String>,
    notes: Option<String>,
    status: String,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    posted_by_id: Option<Uuid>,
    posted_by_username: Option<String>,
    posted_by_email: Option<String>,
    cancelled_by_id: Option<Uuid>,
    cancelled_by_username: Option<String>,
    cancelled_by_email: Option<String>,
}

impl TryFrom<TransferRow> for StockTransferRecord {
    type Error = DomainError;
    fn try_from(r: TransferRow) -> Result<Self, Self::Error> {
        Ok(StockTransferRecord {
            id: r.id,
            transfer_number: r.transfer_number,
            transferred_at: r.transferred_at,
            reason: r.reason,
            notes: r.notes,
            status: StockDocStatus::from_str(&r.status)?,
            line_count: count(r.line_count),
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            posted_by: user_ref(r.posted_by_id, r.posted_by_username, r.posted_by_email),
            posted_at: r.posted_at,
            cancelled_by: user_ref(
                r.cancelled_by_id,
                r.cancelled_by_username,
                r.cancelled_by_email,
            ),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LineRow {
    id: Uuid,
    transfer_id: Uuid,
    line_no: i32,
    from_bin_id: Uuid,
    to_bin_id: Uuid,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    #[sqlx(flatten)]
    lot: LotSummaryCols,
    #[sqlx(flatten)]
    item: ItemCols,
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &StockTransferFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &["t.transfer_number", "t.reason", "t.notes"],
            q,
        );
    }
    if let Some(status) = f.status {
        cond.next(qb).push("t.status = ").push_bind(status.as_str());
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_transfer_lines x WHERE x.transfer_id = t.id \
                 AND x.item_id = ",
            )
            .push_bind(item_id)
            .push(")");
    }
    if let Some(lot_id) = f.lot_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_transfer_lines x WHERE x.transfer_id = t.id \
                 AND x.lot_id = ",
            )
            .push_bind(lot_id)
            .push(")");
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_transfer_lines x \
                 JOIN storage_bins xb ON xb.id IN (x.from_bin_id, x.to_bin_id) \
                 JOIN warehouse_zones xz ON xz.id = xb.zone_id \
                 WHERE x.transfer_id = t.id AND xz.location_id = ",
            )
            .push_bind(location_id)
            .push(")");
    }
    if let Some(from) = f.date_from {
        cond.next(qb)
            .push("(t.transferred_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE >= ")
            .push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb)
            .push("(t.transferred_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE <= ")
            .push_bind(to);
    }
}

fn transfer_order_by(f: &StockTransferFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            StockTransferSort::TransferNumber => ("t.transfer_number", ""),
            StockTransferSort::TransferredAt => ("t.transferred_at", ""),
            // Thứ tự nghiệp vụ, không theo chữ cái.
            StockTransferSort::Status => (
                "CASE t.status WHEN 'DRAFT' THEN 0 WHEN 'POSTED' THEN 1 ELSE 2 END",
                "",
            ),
            StockTransferSort::CreatedAt => ("t.created_at", ""),
            StockTransferSort::UpdatedAt => ("t.updated_at", ""),
        },
        "t.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<StockTransferDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_TRANSFER);
    qb.push(" WHERE t.id = ").push_bind(id);
    let row: Option<TransferRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let rows: Vec<LineRow> = sqlx::query_as(SELECT_LINES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut bin_ids: Vec<Uuid> = rows
        .iter()
        .flat_map(|r| [r.from_bin_id, r.to_bin_id])
        .collect();
    bin_ids.sort_unstable();
    bin_ids.dedup();
    let bins = fetch_bins(conn, &bin_ids).await?;
    let bin = |id: Uuid| {
        bins.get(&id)
            .cloned()
            .ok_or_else(|| RepoError::Unexpected(format!("thiếu vị trí {id}").into()))
    };
    let mut lines = Vec::with_capacity(rows.len());
    for r in rows {
        lines.push(StockTransferLineRecord {
            id: r.id,
            transfer_id: r.transfer_id,
            line_no: r.line_no,
            item: r.item.try_into()?,
            lot: r.lot.try_into()?,
            from_bin: bin(r.from_bin_id)?,
            to_bin: bin(r.to_bin_id)?,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            qty: r.qty,
            qty_base: r.qty_base,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        });
    }
    Ok(Some(StockTransferDetail {
        transfer: row.try_into()?,
        lines,
    }))
}

/// Đọc lại chi tiết sau khi ghi trong cùng transaction (phải còn tồn tại).
async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<StockTransferDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

/// Đầu phiếu đã khoá `FOR UPDATE`.
struct LockedTransfer {
    status: StockDocStatus,
    number: String,
    at: DateTime<Utc>,
}

async fn lock_transfer(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedTransfer>, RepoError> {
    let row: Option<(String, String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT status, transfer_number, transferred_at FROM stock_transfers \
         WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|(status, number, at)| {
        Ok(LockedTransfer {
            status: StockDocStatus::from_str(&status)?,
            number,
            at,
        })
    })
    .transpose()
}

/// Khoá đầu phiếu và đòi phiếu nháp.
async fn lock_draft(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Result<LockedTransfer, TransferWrite<()>>, RepoError> {
    Ok(match lock_transfer(conn, id).await? {
        None => Err(TransferWrite::NotFound),
        Some(t) if t.status != StockDocStatus::Draft => Err(TransferWrite::WrongStatus(t.status)),
        Some(t) => Ok(t),
    })
}

/// `TransferWrite<()>` không mang dữ liệu → đổi sang kiểu kết quả khác.
fn retype<T>(w: TransferWrite<()>) -> TransferWrite<T> {
    match w {
        TransferWrite::Done(()) => unreachable!("chỉ đổi kiểu cho kết quả lỗi"),
        TransferWrite::NotFound => TransferWrite::NotFound,
        TransferWrite::LineNotFound => TransferWrite::LineNotFound,
        TransferWrite::WrongStatus(s) => TransferWrite::WrongStatus(s),
        TransferWrite::LinesRejected(r) => TransferWrite::LinesRejected(r),
        TransferWrite::NoLines => TransferWrite::NoLines,
        TransferWrite::Shortfall(s) => TransferWrite::Shortfall(s),
        TransferWrite::BinsCounting(b) => TransferWrite::BinsCounting(b),
    }
}

// ---------------------------------------------------------------- kiểm tra dòng

/// Các trường của một dòng cần kiểm tra (đã áp patch).
#[derive(Debug, Clone, Copy)]
struct LineInput {
    line_no: i32,
    lot_id: Uuid,
    from_bin_id: Uuid,
    to_bin_id: Uuid,
}

struct LotInfo {
    item_id: Uuid,
    status: LotStatus,
    received_at: DateTime<Utc>,
    item_type: ItemType,
    base_uom_id: Uuid,
}

struct LineChecks {
    /// Lý do đầu tiên của mỗi dòng sai, theo thứ tự dòng.
    rejected: Vec<(i32, TransferLineRejection)>,
    lots: HashMap<Uuid, LotInfo>,
}

/// Kiểm tra lô / vị trí của các dòng. `posting = Some(thời điểm chuyển)`: khoá vị trí rồi lô
/// (`FOR SHARE`), thêm kiểm kê đang đếm và thời điểm nhận lô.
async fn check_lines(
    conn: &mut PgConnection,
    lines: &[LineInput],
    posting: Option<DateTime<Utc>>,
) -> Result<LineChecks, RepoError> {
    let bin_ids: Vec<Uuid> = lines
        .iter()
        .flat_map(|l| [l.from_bin_id, l.to_bin_id])
        .collect();
    let bins = lock_bins(conn, &bin_ids).await?;

    let mut lot_ids: Vec<Uuid> = lines.iter().map(|l| l.lot_id).collect();
    lot_ids.sort_unstable();
    lot_ids.dedup();
    let sql = if posting.is_some() {
        SELECT_LOTS_LOCKED.as_str()
    } else {
        SELECT_LOTS
    };
    #[allow(clippy::type_complexity)]
    let rows: Vec<(Uuid, Uuid, String, DateTime<Utc>, String, Uuid)> = sqlx::query_as(sql)
        .bind(&lot_ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let lots: HashMap<Uuid, LotInfo> = rows
        .into_iter()
        .map(
            |(id, item_id, status, received_at, item_type, base_uom_id)| {
                Ok((
                    id,
                    LotInfo {
                        item_id,
                        status: LotStatus::from_str(&status)?,
                        received_at,
                        item_type: ItemType::from_str(&item_type)?,
                        base_uom_id,
                    },
                ))
            },
        )
        .collect::<Result<_, DomainError>>()?;

    let mut rejected = Vec::new();
    for line in lines {
        use TransferLineRejection::*;
        let Some(lot) = lots.get(&line.lot_id) else {
            rejected.push((line.line_no, LotNotFound));
            continue;
        };
        let problem = match (bins.get(&line.from_bin_id), bins.get(&line.to_bin_id)) {
            (None, _) => Some(FromBinNotFound),
            (_, None) => Some(ToBinNotFound),
            _ if line.from_bin_id == line.to_bin_id => Some(SameBin),
            (Some(_), Some(to)) if !to.usable => Some(ToBinInactive),
            (Some(_), Some(to)) if to.zone_type != lot.item_type.zone_type() => {
                Some(ToBinZoneMismatch)
            }
            (Some(_), Some(to)) if !transfer_bin_allowed(lot.status, to.bin_type) => {
                Some(ToBinTypeMismatch(lot.status))
            }
            (Some(from), Some(to)) if posting.is_some() && (from.counting || to.counting) => {
                Some(BinCounting)
            }
            _ => posting
                .filter(|at| *at < lot.received_at)
                .map(|_| BeforeLotReceived),
        };
        rejected.extend(problem.map(|r| (line.line_no, r)));
    }
    Ok(LineChecks { rejected, lots })
}

fn unit_rejection(r: UnitRejection) -> TransferLineRejection {
    match r {
        UnitRejection::NotUsable => TransferLineRejection::UomNotUsable,
        UnitRejection::FactorTooPrecise => TransferLineRejection::FactorTooPrecise,
    }
}

/// Dòng đã kiểm: hàng của lô + đơn vị (vắng → đơn vị chính).
struct ResolvedLine {
    item_id: Uuid,
    uom_id: Uuid,
    unit: ResolvedUnit,
}

async fn resolve_line_unit(
    conn: &mut PgConnection,
    lot: &LotInfo,
    uom_id: Option<Uuid>,
) -> Result<Result<ResolvedLine, TransferLineRejection>, RepoError> {
    let uom_id = uom_id.unwrap_or(lot.base_uom_id);
    Ok(resolve_unit(conn, lot.item_id, uom_id)
        .await?
        .map(|unit| ResolvedLine {
            item_id: lot.item_id,
            uom_id,
            unit,
        })
        .map_err(unit_rejection))
}

/// Kiểm tra dòng mới + lấy đơn vị. `Err` = lý do dòng sai.
async fn resolve_new_line(
    conn: &mut PgConnection,
    line_no: i32,
    line: &NewTransferLine,
) -> Result<Result<ResolvedLine, TransferLineRejection>, RepoError> {
    let input = LineInput {
        line_no,
        lot_id: line.lot_id,
        from_bin_id: line.from_bin_id,
        to_bin_id: line.to_bin_id,
    };
    let checks = check_lines(conn, &[input], None).await?;
    if let Some((_, rejection)) = checks.rejected.first() {
        return Ok(Err(*rejection));
    }
    let lot = &checks.lots[&line.lot_id];
    resolve_line_unit(conn, lot, line.uom_id).await
}

async fn insert_line(
    conn: &mut PgConnection,
    transfer_id: Uuid,
    line_no: i32,
    line: &NewTransferLine,
    resolved: &ResolvedLine,
) -> Result<(), RepoError> {
    sqlx::query(INSERT_LINE)
        .bind(transfer_id)
        .bind(line_no)
        .bind(resolved.item_id)
        .bind(line.lot_id)
        .bind(line.from_bin_id)
        .bind(line.to_bin_id)
        .bind(resolved.uom_id)
        .bind(&resolved.unit.uom_code)
        .bind(&resolved.unit.uom_name)
        .bind(resolved.unit.factor)
        .bind(line.qty)
        .bind(line.notes.as_deref())
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

/// Dòng đọc lúc ghi sổ.
#[derive(sqlx::FromRow)]
struct PostLine {
    id: Uuid,
    line_no: i32,
    lot_id: Uuid,
    from_bin_id: Uuid,
    to_bin_id: Uuid,
    qty_base: Decimal,
}

impl StockTransferRepo for PgStockTransferRepo {
    async fn list(
        &self,
        filter: &StockTransferFilter,
        page: PageRequest,
    ) -> Result<Paged<StockTransferRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM stock_transfers t");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_TRANSFER);
        push_filters(&mut rows, filter);
        rows.push(transfer_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<TransferRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(StockTransferRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<StockTransferDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        transfer: NewStockTransfer,
        actor: &str,
    ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;

        // Kiểm tra hết các dòng trước khi lấy số phiếu, báo mọi dòng sai một lần.
        let inputs: Vec<LineInput> = (1..)
            .zip(&transfer.lines)
            .map(|(line_no, l)| LineInput {
                line_no,
                lot_id: l.lot_id,
                from_bin_id: l.from_bin_id,
                to_bin_id: l.to_bin_id,
            })
            .collect();
        let checks = check_lines(&mut tx, &inputs, None).await?;
        let mut rejected = checks.rejected;
        let bad: HashSet<i32> = rejected.iter().map(|(no, _)| *no).collect();
        let mut resolved = Vec::with_capacity(transfer.lines.len());
        for (line_no, line) in (1..).zip(&transfer.lines) {
            if bad.contains(&line_no) {
                continue;
            }
            let lot = &checks.lots[&line.lot_id];
            match resolve_line_unit(&mut tx, lot, line.uom_id).await? {
                Ok(r) => resolved.push(r),
                Err(r) => rejected.push((line_no, r)),
            }
        }
        if !rejected.is_empty() {
            rejected.sort_by_key(|(no, _)| *no);
            return Ok(TransferWrite::LinesRejected(rejected));
        }

        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_transfers (transfer_number, transferred_at, reason, notes, \
             created_by) VALUES ($1, COALESCE($2, now()), $3, $4, $5) RETURNING id",
        )
        .bind(&number)
        .bind(transfer.transferred_at)
        .bind(transfer.reason.as_deref())
        .bind(transfer.notes.as_deref())
        .bind(transfer.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        for ((line_no, line), r) in (1..).zip(&transfer.lines).zip(&resolved) {
            insert_line(&mut tx, id, line_no, line, r).await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(TransferWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: StockTransferPatch,
        actor: &str,
    ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, id).await? {
            return Ok(retype(w));
        }
        sqlx::query(
            "UPDATE stock_transfers SET transferred_at = COALESCE($2, transferred_at), \
             reason = CASE WHEN $3 THEN $4 ELSE reason END, \
             notes = CASE WHEN $5 THEN $6 ELSE notes END WHERE id = $1",
        )
        .bind(id)
        .bind(patch.transferred_at)
        .bind(patch.reason.is_some())
        .bind(patch.reason.as_ref().and_then(|r| r.as_deref()))
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(TransferWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<TransferWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, id).await? {
            return Ok(w);
        }
        for sql in [
            "DELETE FROM stock_transfer_lines WHERE transfer_id = $1",
            "DELETE FROM stock_transfers WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(TransferWrite::Done(()))
    }

    async fn add_line(
        &self,
        transfer_id: Uuid,
        line: NewTransferLine,
        actor: &str,
    ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, transfer_id).await? {
            return Ok(retype(w));
        }
        // Phiếu đã khoá → không có dòng nào chen vào giữa lúc tính và lúc ghi.
        let line_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(line_no), 0) + 1 FROM stock_transfer_lines \
             WHERE transfer_id = $1",
        )
        .bind(transfer_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let resolved = match resolve_new_line(&mut tx, line_no, &line).await? {
            Ok(r) => r,
            Err(r) => return Ok(TransferWrite::LinesRejected(vec![(line_no, r)])),
        };
        insert_line(&mut tx, transfer_id, line_no, &line, &resolved).await?;

        let detail = refetch(&mut tx, transfer_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(TransferWrite::Done(detail))
    }

    async fn update_line(
        &self,
        transfer_id: Uuid,
        line_id: Uuid,
        patch: TransferLinePatch,
        actor: &str,
    ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, transfer_id).await? {
            return Ok(retype(w));
        }
        let current: Option<(i32, Uuid, Uuid, Uuid)> = sqlx::query_as(
            "SELECT line_no, lot_id, from_bin_id, to_bin_id FROM stock_transfer_lines \
             WHERE id = $2 AND transfer_id = $1",
        )
        .bind(transfer_id)
        .bind(line_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((line_no, lot_id, from_bin_id, to_bin_id)) = current else {
            return Ok(TransferWrite::LineNotFound);
        };

        let input = LineInput {
            line_no,
            lot_id,
            from_bin_id: patch.from_bin_id.unwrap_or(from_bin_id),
            to_bin_id: patch.to_bin_id.unwrap_or(to_bin_id),
        };
        let checks = check_lines(&mut tx, &[input], None).await?;
        if !checks.rejected.is_empty() {
            return Ok(TransferWrite::LinesRejected(checks.rejected));
        }
        let unit = match patch.uom_id {
            None => None,
            Some(uom_id) => {
                match resolve_line_unit(&mut tx, &checks.lots[&lot_id], Some(uom_id)).await? {
                    Ok(r) => Some(r.unit),
                    Err(r) => return Ok(TransferWrite::LinesRejected(vec![(line_no, r)])),
                }
            }
        };

        sqlx::query(UPDATE_LINE)
            .bind(transfer_id)
            .bind(line_id)
            .bind(patch.from_bin_id)
            .bind(patch.to_bin_id)
            .bind(patch.uom_id)
            .bind(unit.as_ref().map(|u| u.uom_code.as_str()))
            .bind(unit.as_ref().map(|u| u.uom_name.as_str()))
            .bind(unit.as_ref().map(|u| u.factor))
            .bind(patch.qty)
            .bind(patch.notes.is_some())
            .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, transfer_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(TransferWrite::Done(detail))
    }

    async fn delete_line(
        &self,
        transfer_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<TransferWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        if let Err(w) = lock_draft(&mut tx, transfer_id).await? {
            return Ok(w);
        }
        let deleted =
            sqlx::query("DELETE FROM stock_transfer_lines WHERE id = $2 AND transfer_id = $1")
                .bind(transfer_id)
                .bind(line_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
        if deleted == 0 {
            return Ok(TransferWrite::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(TransferWrite::Done(()))
    }

    async fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let locked = match lock_draft(&mut tx, id).await? {
            Ok(locked) => locked,
            Err(w) => return Ok(retype(w)),
        };
        let lines: Vec<PostLine> = sqlx::query_as(
            "SELECT id, line_no, lot_id, from_bin_id, to_bin_id, qty_base \
             FROM stock_transfer_lines WHERE transfer_id = $1 ORDER BY line_no",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if lines.is_empty() {
            return Ok(TransferWrite::NoLines);
        }

        // Kiểm tra lại mọi dòng theo trạng thái lô / vị trí lúc ghi sổ.
        let inputs: Vec<LineInput> = lines
            .iter()
            .map(|l| LineInput {
                line_no: l.line_no,
                lot_id: l.lot_id,
                from_bin_id: l.from_bin_id,
                to_bin_id: l.to_bin_id,
            })
            .collect();
        let checks = check_lines(&mut tx, &inputs, Some(locked.at)).await?;
        if !checks.rejected.is_empty() {
            return Ok(TransferWrite::LinesRejected(checks.rejected));
        }

        // Đủ tồn ở vị trí đi sau khi gộp mọi dòng (dòng nối tiếp A→B, B→C được tính ròng).
        let mut delta: HashMap<(Uuid, Uuid), Decimal> = HashMap::new();
        for l in &lines {
            *delta.entry((l.lot_id, l.from_bin_id)).or_default() -= l.qty_base;
            *delta.entry((l.lot_id, l.to_bin_id)).or_default() += l.qty_base;
        }
        let short = check_shortfalls(&mut tx, &delta).await?;
        if !short.is_empty() {
            return Ok(TransferWrite::Shortfall(short));
        }

        // Ghi mọi bút toán nhập trước, rồi mới xuất: tồn không âm giữa chừng dù dòng nối tiếp
        // nhau theo thứ tự nào.
        let ins = lines.iter().map(|l| NewMovement {
            movement_type: MovementType::TransferIn,
            lot_id: l.lot_id,
            bin_id: l.to_bin_id,
            qty_base: l.qty_base,
            source_line_id: l.id,
        });
        let outs = lines.iter().map(|l| NewMovement {
            movement_type: MovementType::TransferOut,
            lot_id: l.lot_id,
            bin_id: l.from_bin_id,
            qty_base: -l.qty_base,
            source_line_id: l.id,
        });
        let moves: Vec<NewMovement> = ins.chain(outs).collect();
        post_movements(&mut tx, SOURCE, locked.at, user_id, &moves).await?;
        sqlx::query(
            "UPDATE stock_transfers SET status = 'POSTED', posted_by = $2, posted_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(TransferWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<TransferWrite<StockTransferDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_transfer(&mut tx, id).await? else {
            return Ok(TransferWrite::NotFound);
        };
        if locked.status != StockDocStatus::Posted {
            return Ok(TransferWrite::WrongStatus(locked.status));
        }
        let notes = format!("Huỷ phiếu {}", locked.number);
        match reverse_source(&mut tx, SOURCE, id, user_id, &notes).await? {
            Reversal::Done(_) => {}
            Reversal::BinsCounting(bins) => return Ok(TransferWrite::BinsCounting(bins)),
            Reversal::Shortfall(short) => return Ok(TransferWrite::Shortfall(short)),
        }
        sqlx::query(
            "UPDATE stock_transfers SET status = 'CANCELLED', cancelled_by = $2, \
             cancelled_at = now(), cancel_reason = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .bind(&reason)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(TransferWrite::Done(detail))
    }
}
