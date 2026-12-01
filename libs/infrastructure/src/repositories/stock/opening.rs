//! Phiếu tồn đầu kỳ: nháp + dòng, ghi sổ (tạo / dùng lại lô + bút toán `OPENING`), huỷ (đảo).
//!
//! Alias riêng: `o` = stock_openings, `ol` = stock_opening_lines, `pl` = lô đã gắn cho dòng lúc
//! ghi sổ. Kiểm tra dòng chạy theo lô (một câu cho mọi dòng) để phiếu 500 dòng vẫn nhanh.

use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        item::ItemType,
        notification::{NotificationEntity, NotificationType},
        package::split_packages,
        stock::{LotStatus, MovementType, StockDocStatus, VendorLotRef},
        stock_opening::{
            LotCodeRef, StockOpeningDetail, StockOpeningLineRecord, StockOpeningRecord,
            opening_bin_allowed,
        },
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock_opening::{
            NewOpeningLine, NewStockOpening, OpeningLinePatch, OpeningLineRejection, OpeningWrite,
            StockOpeningFilter, StockOpeningPatch, StockOpeningRepo, StockOpeningSort,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool, Postgres, QueryBuilder,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{
    BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols,
    ledger::{
        NewLot, NewMovement, Reversal, Source, create_lot, create_packages, lock_bins,
        post_movements, record_status_event, reverse_source, vn_day_start, void_packages,
    },
    partial_date, user_ref, vendor_ref,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        doc_number::next_document_number,
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::{
        catalog::{
            count,
            item::{ResolvedUnit, UnitRejection, resolve_unit},
        },
        notification,
    },
};

/// Loại chứng từ trong `document_number_counters`.
const DOC_TYPE: &str = "OB";
const SOURCE: Source = Source::OpeningLine;

#[derive(Clone)]
pub struct PgStockOpeningRepo {
    pool: PgPool,
}

impl PgStockOpeningRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Đầu phiếu + người tạo / ghi sổ / huỷ + số dòng và tổng giá trị. Ghép thêm WHERE / ORDER BY.
const SELECT_OPENING: &str = "SELECT o.id, o.opening_number, o.opening_date, o.status, o.notes, \
     o.posted_at, o.cancelled_at, o.cancel_reason, o.created_at, o.updated_at, \
     t.line_count, COALESCE(t.total_value_vnd, 0) AS total_value_vnd, \
     cu.id AS created_by_id, cu.username AS created_by_username, cu.email AS created_by_email, \
     pu.id AS posted_by_id, pu.username AS posted_by_username, pu.email AS posted_by_email, \
     xu.id AS cancelled_by_id, xu.username AS cancelled_by_username, \
     xu.email AS cancelled_by_email \
     FROM stock_openings o \
     JOIN users cu ON cu.id = o.created_by \
     LEFT JOIN users pu ON pu.id = o.posted_by \
     LEFT JOIN users xu ON xu.id = o.cancelled_by \
     CROSS JOIN LATERAL (SELECT count(*) AS line_count, \
                         sum(round(ol.qty_base * ol.unit_cost_vnd, 2)) AS total_value_vnd \
                         FROM stock_opening_lines ol WHERE ol.opening_id = o.id) t";

static SELECT_LINES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT ol.id, ol.opening_id, ol.line_no, ol.uom_id, ol.uom_code, ol.uom_name, \
         ol.conversion_factor, ol.qty, ol.qty_base, ol.lot_code, ol.lot_status, ol.unit_cost_vnd, \
         round(ol.qty_base * ol.unit_cost_vnd, 2) AS value_vnd, ol.package_count, ol.notes, \
         ol.created_at, \
         ol.updated_at, pl.id AS posted_lot_id, pl.lot_code AS posted_lot_code, \
         vl.id AS vendor_lot_id, vl.vendor_lot_code, vl.manufacturer, vl.mfg_date, \
         vl.mfg_date_precision, vl.expiry_date, vl.expiry_date_precision, \
         vl.coa_file_id IS NOT NULL AS has_coa, \
         lv.id AS vendor_id, lv.code AS vendor_code, lv.name AS vendor_name, \
         lv.is_active AS vendor_is_active, {ITEM_COLUMNS}, {BIN_COLUMNS} \
         FROM stock_opening_lines ol \
         JOIN items i ON i.id = ol.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         JOIN storage_bins sb ON sb.id = ol.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         LEFT JOIN vendor_lots vl ON vl.id = ol.vendor_lot_id \
         LEFT JOIN vendors lv ON lv.id = vl.vendor_id \
         LEFT JOIN lots pl ON pl.id = ol.lot_id \
         WHERE ol.opening_id = $1 \
         ORDER BY ol.line_no"
    )
});

const INSERT_LINE: &str = r#"
    INSERT INTO stock_opening_lines
        (opening_id, line_no, item_id, storage_bin_id, uom_id, uom_code, uom_name,
         conversion_factor, qty, lot_code, vendor_lot_id, lot_status, unit_cost_vnd, notes,
         package_count)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
"#;

/// Đổi đơn vị thì đổi cả bản chụp (`$4`–`$7` cùng có hoặc cùng NULL). `$9` / `$11` / `$15` /
/// `$17` = có đổi mã lô / lô NCC / ghi chú / số thùng không (giá trị NULL = xoá).
const UPDATE_LINE: &str = r#"
    UPDATE stock_opening_lines
    SET storage_bin_id = COALESCE($3::UUID, storage_bin_id),
        uom_id = COALESCE($4::UUID, uom_id),
        uom_code = COALESCE($5::VARCHAR, uom_code),
        uom_name = COALESCE($6::VARCHAR, uom_name),
        conversion_factor = COALESCE($7::NUMERIC, conversion_factor),
        qty = COALESCE($8::NUMERIC, qty),
        lot_code = CASE WHEN $9::BOOLEAN THEN $10::VARCHAR ELSE lot_code END,
        vendor_lot_id = CASE WHEN $11::BOOLEAN THEN $12::UUID ELSE vendor_lot_id END,
        lot_status = COALESCE($13::VARCHAR, lot_status),
        unit_cost_vnd = COALESCE($14::NUMERIC, unit_cost_vnd),
        notes = CASE WHEN $15::BOOLEAN THEN $16::TEXT ELSE notes END,
        package_count = CASE WHEN $17::BOOLEAN THEN $18::INT ELSE package_count END
    WHERE id = $2 AND opening_id = $1
"#;

/// Lô đang có mã này + còn "sống" không: có bút toán KHÁC bút toán của phiếu tồn đầu đã huỷ
/// (lô chỉ còn bút toán của phiếu đã huỷ thì tồn 0, mã được dùng lại).
const LOT_CODE_STATE: &str = r#"
    SELECT l.lot_code, l.id, l.item_id,
           EXISTS (SELECT 1 FROM inventory_movements m
                   WHERE m.lot_id = l.id
                     AND NOT EXISTS (SELECT 1 FROM stock_opening_lines sol
                                     JOIN stock_openings so ON so.id = sol.opening_id
                                     WHERE sol.id = m.opening_line_id
                                       AND so.status = 'CANCELLED')) AS live
    FROM lots l
    WHERE l.lot_code = ANY($1)
"#;

/// Dùng lại lô tồn 0 của phiếu tồn đầu đã huỷ: nhận giá vốn / trạng thái / lô NCC của dòng mới.
const RESET_LOT: &str = r#"
    UPDATE lots
    SET vendor_lot_id = $2, status = $3::VARCHAR, unit_cost_vnd = $4, received_at = $5,
        released_at = CASE WHEN $3::VARCHAR = 'RELEASED' THEN now() END,
        released_by = CASE WHEN $3::VARCHAR = 'RELEASED' THEN $6::UUID END,
        rejected_at = CASE WHEN $3::VARCHAR = 'REJECTED' THEN now() END,
        rejected_by = CASE WHEN $3::VARCHAR = 'REJECTED' THEN $6::UUID END,
        qc_notes = $7
    WHERE id = $1
"#;

#[derive(sqlx::FromRow)]
struct OpeningRow {
    id: Uuid,
    opening_number: String,
    opening_date: NaiveDate,
    status: String,
    notes: Option<String>,
    posted_at: Option<DateTime<Utc>>,
    cancelled_at: Option<DateTime<Utc>>,
    cancel_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    line_count: i64,
    total_value_vnd: Decimal,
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

impl TryFrom<OpeningRow> for StockOpeningRecord {
    type Error = DomainError;
    fn try_from(r: OpeningRow) -> Result<Self, Self::Error> {
        Ok(StockOpeningRecord {
            id: r.id,
            opening_number: r.opening_number,
            opening_date: r.opening_date,
            status: StockDocStatus::from_str(&r.status)?,
            notes: r.notes,
            line_count: count(r.line_count),
            total_value_vnd: r.total_value_vnd,
            created_by: domain::entities::purchase_order::UserRef {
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
    opening_id: Uuid,
    line_no: i32,
    uom_id: Uuid,
    uom_code: String,
    uom_name: String,
    conversion_factor: Decimal,
    qty: Decimal,
    qty_base: Decimal,
    lot_code: Option<String>,
    lot_status: String,
    unit_cost_vnd: Decimal,
    value_vnd: Decimal,
    package_count: Option<i32>,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    posted_lot_id: Option<Uuid>,
    posted_lot_code: Option<String>,
    vendor_lot_id: Option<Uuid>,
    vendor_lot_code: Option<String>,
    manufacturer: Option<String>,
    mfg_date: Option<NaiveDate>,
    mfg_date_precision: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    has_coa: Option<bool>,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    #[sqlx(flatten)]
    item: ItemCols,
    #[sqlx(flatten)]
    bin: BinCols,
}

impl TryFrom<LineRow> for StockOpeningLineRecord {
    type Error = DomainError;
    fn try_from(r: LineRow) -> Result<Self, Self::Error> {
        let vendor_lot = match (r.vendor_lot_id, r.vendor_lot_code) {
            (Some(id), Some(vendor_lot_code)) => Some(VendorLotRef {
                id,
                vendor_lot_code,
                vendor: vendor_ref(
                    r.vendor_id,
                    r.vendor_code,
                    r.vendor_name,
                    r.vendor_is_active,
                ),
                manufacturer: r.manufacturer,
                mfg: partial_date(r.mfg_date, r.mfg_date_precision.as_deref())?,
                expiry: partial_date(r.expiry_date, r.expiry_date_precision.as_deref())?,
                has_coa: r.has_coa.unwrap_or(false),
            }),
            _ => None,
        };
        let lot = match (r.posted_lot_id, r.posted_lot_code) {
            (Some(id), Some(lot_code)) => Some(LotCodeRef { id, lot_code }),
            _ => None,
        };
        Ok(StockOpeningLineRecord {
            id: r.id,
            opening_id: r.opening_id,
            line_no: r.line_no,
            item: r.item.try_into()?,
            bin: r.bin.try_into()?,
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor,
            qty: r.qty,
            qty_base: r.qty_base,
            lot_code: r.lot_code,
            vendor_lot,
            lot_status: LotStatus::from_str(&r.lot_status)?,
            unit_cost_vnd: r.unit_cost_vnd,
            value_vnd: r.value_vnd,
            lot,
            package_count: r.package_count,
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &StockOpeningFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(&mut cond, qb, &["o.opening_number", "o.notes"], q);
    }
    if let Some(status) = f.status {
        cond.next(qb).push("o.status = ").push_bind(status.as_str());
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb)
            .push("EXISTS (SELECT 1 FROM stock_opening_lines x WHERE x.opening_id = o.id AND x.item_id = ")
            .push_bind(item_id)
            .push(")");
    }
    if let Some(from) = f.date_from {
        cond.next(qb).push("o.opening_date >= ").push_bind(from);
    }
    if let Some(to) = f.date_to {
        cond.next(qb).push("o.opening_date <= ").push_bind(to);
    }
}

fn opening_order_by(f: &StockOpeningFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            StockOpeningSort::OpeningNumber => ("o.opening_number", ""),
            StockOpeningSort::OpeningDate => ("o.opening_date", ""),
            // Thứ tự nghiệp vụ, không theo chữ cái.
            StockOpeningSort::Status => (
                "CASE o.status WHEN 'DRAFT' THEN 0 WHEN 'POSTED' THEN 1 ELSE 2 END",
                "",
            ),
            StockOpeningSort::CreatedAt => ("o.created_at", ""),
            StockOpeningSort::UpdatedAt => ("o.updated_at", ""),
        },
        "o.id",
    )
}

async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<StockOpeningDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_OPENING);
    qb.push(" WHERE o.id = ").push_bind(id);
    let row: Option<OpeningRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let lines: Vec<LineRow> = sqlx::query_as(SELECT_LINES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(Some(StockOpeningDetail {
        opening: row.try_into()?,
        lines: lines
            .into_iter()
            .map(StockOpeningLineRecord::try_from)
            .collect::<Result<_, _>>()?,
    }))
}

/// Đọc lại chi tiết sau khi ghi trong cùng transaction (phải còn tồn tại).
async fn refetch(conn: &mut PgConnection, id: Uuid) -> Result<StockOpeningDetail, RepoError> {
    fetch_detail(conn, id).await?.ok_or(RepoError::NotFound)
}

/// Đầu phiếu đã khoá `FOR UPDATE`.
struct LockedOpening {
    status: StockDocStatus,
    number: String,
    date: NaiveDate,
}

async fn lock_opening(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedOpening>, RepoError> {
    let row: Option<(String, String, NaiveDate)> = sqlx::query_as(
        "SELECT status, opening_number, opening_date FROM stock_openings WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|(status, number, date)| {
        Ok(LockedOpening {
            status: StockDocStatus::from_str(&status)?,
            number,
            date,
        })
    })
    .transpose()
}

// ---------------------------------------------------------------- kiểm tra dòng

/// Các trường của một dòng cần kiểm tra (đã áp patch).
struct LineInput<'a> {
    line_no: i32,
    item_id: Uuid,
    bin_id: Uuid,
    lot_status: LotStatus,
    vendor_lot_id: Option<Uuid>,
    lot_code: Option<&'a str>,
}

/// Lô đang có mã của dòng.
struct ExistingLot {
    id: Uuid,
    item_id: Uuid,
    /// Có bút toán ngoài phiếu tồn đầu đã huỷ → không dùng lại được.
    live: bool,
}

struct LineChecks {
    /// Lý do đầu tiên của mỗi dòng sai, theo `line_no`.
    rejected: Vec<(i32, OpeningLineRejection)>,
    /// Mã lô → lô có sẵn dùng lại được (chỉ có khi mọi dòng hợp lệ).
    reusable: HashMap<String, Uuid>,
}

/// Kiểm tra hàng / vị trí / lô NCC / mã lô của các dòng. `posting`: thêm kiểm kê đang đếm và
/// khoá lô có sẵn `FOR UPDATE` (hai phiếu cùng dùng lại một mã chạy nối tiếp).
async fn check_lines(
    conn: &mut PgConnection,
    lines: &[LineInput<'_>],
    posting: bool,
) -> Result<LineChecks, RepoError> {
    let mut item_ids: Vec<Uuid> = lines.iter().map(|l| l.item_id).collect();
    item_ids.sort_unstable();
    item_ids.dedup();
    // FOR SHARE: hàng không bị tắt / thôi quản lý tồn xen giữa lúc kiểm tra và lúc ghi.
    let items: HashMap<Uuid, (bool, bool, String)> = sqlx::query_as(
        "SELECT id, is_active, is_stock_tracked, item_type FROM items \
         WHERE id = ANY($1) ORDER BY id FOR SHARE",
    )
    .bind(&item_ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?
    .into_iter()
    .map(|(id, active, tracked, t): (Uuid, bool, bool, String)| (id, (active, tracked, t)))
    .collect();

    let bin_ids: Vec<Uuid> = lines.iter().map(|l| l.bin_id).collect();
    let bins = lock_bins(conn, &bin_ids).await?;

    let vendor_lot_ids: Vec<Uuid> = lines.iter().filter_map(|l| l.vendor_lot_id).collect();
    let vendor_lots: HashMap<Uuid, Uuid> = if vendor_lot_ids.is_empty() {
        HashMap::new()
    } else {
        sqlx::query_as("SELECT id, item_id FROM vendor_lots WHERE id = ANY($1)")
            .bind(&vendor_lot_ids)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?
            .into_iter()
            .collect()
    };

    let mut codes: Vec<&str> = lines.iter().filter_map(|l| l.lot_code).collect();
    codes.sort_unstable();
    codes.dedup();
    let existing = existing_lots(conn, &codes, posting).await?;

    let mut rejected = Vec::new();
    for line in lines {
        let reject = |r| Some((line.line_no, r));
        let problem = match items.get(&line.item_id) {
            None => reject(OpeningLineRejection::ItemNotFound),
            Some((false, _, _)) => reject(OpeningLineRejection::ItemInactive),
            Some((true, false, _)) => reject(OpeningLineRejection::ItemUntracked),
            Some((true, true, item_type)) => {
                let zone_type = ItemType::from_str(item_type)?.zone_type();
                match bins.get(&line.bin_id) {
                    None => reject(OpeningLineRejection::BinNotFound),
                    Some(b) if !b.usable => reject(OpeningLineRejection::BinInactive),
                    Some(b) if b.zone_type != zone_type => {
                        reject(OpeningLineRejection::BinZoneMismatch)
                    }
                    Some(b) if !opening_bin_allowed(line.lot_status, b.bin_type) => {
                        reject(OpeningLineRejection::BinTypeMismatch)
                    }
                    Some(b) if posting && b.counting => reject(OpeningLineRejection::BinCounting),
                    Some(_) => None,
                }
            }
        };
        let problem = problem
            .or_else(|| {
                line.vendor_lot_id
                    .filter(|id| vendor_lots.get(id) != Some(&line.item_id))
                    .and(reject(OpeningLineRejection::VendorLotNotFound))
            })
            .or_else(|| match line.lot_code.and_then(|c| existing.get(c)) {
                Some(lot) if lot.item_id != line.item_id => {
                    reject(OpeningLineRejection::LotCodeOtherItem)
                }
                Some(lot) if lot.live => reject(OpeningLineRejection::LotCodeTaken),
                _ => None,
            });
        rejected.extend(problem);
    }
    let reusable = existing
        .into_iter()
        .filter(|(_, lot)| !lot.live)
        .map(|(code, lot)| (code, lot.id))
        .collect();
    Ok(LineChecks { rejected, reusable })
}

async fn existing_lots(
    conn: &mut PgConnection,
    codes: &[&str],
    lock: bool,
) -> Result<HashMap<String, ExistingLot>, RepoError> {
    if codes.is_empty() {
        return Ok(HashMap::new());
    }
    if lock {
        // Câu riêng: câu kiểm "còn sống" sau đó chạy với snapshot mới, thấy bút toán của phiếu
        // vừa commit trước khi nhả khoá.
        sqlx::query("SELECT id FROM lots WHERE lot_code = ANY($1) ORDER BY id FOR UPDATE")
            .bind(codes)
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    }
    let rows: Vec<(String, Uuid, Uuid, bool)> = sqlx::query_as(LOT_CODE_STATE)
        .bind(codes)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|(code, id, item_id, live)| (code, ExistingLot { id, item_id, live }))
        .collect())
}

fn unit_rejection(r: UnitRejection) -> OpeningLineRejection {
    match r {
        UnitRejection::NotUsable => OpeningLineRejection::UomNotUsable,
        UnitRejection::FactorTooPrecise => OpeningLineRejection::FactorTooPrecise,
    }
}

/// Kiểm tra dòng mới + lấy đơn vị. `Err` = lý do dòng sai.
async fn resolve_new_line(
    conn: &mut PgConnection,
    line_no: i32,
    line: &NewOpeningLine,
) -> Result<Result<ResolvedUnit, OpeningLineRejection>, RepoError> {
    let input = LineInput {
        line_no,
        item_id: line.item_id,
        bin_id: line.storage_bin_id,
        lot_status: line.lot_status,
        vendor_lot_id: line.vendor_lot_id,
        lot_code: line.lot_code.as_deref(),
    };
    let checks = check_lines(conn, &[input], false).await?;
    if let Some((_, rejection)) = checks.rejected.first() {
        return Ok(Err(*rejection));
    }
    Ok(resolve_unit(conn, line.item_id, line.uom_id)
        .await?
        .map_err(unit_rejection))
}

async fn insert_line(
    conn: &mut PgConnection,
    opening_id: Uuid,
    line_no: i32,
    line: &NewOpeningLine,
    unit: &ResolvedUnit,
) -> Result<(), RepoError> {
    sqlx::query(INSERT_LINE)
        .bind(opening_id)
        .bind(line_no)
        .bind(line.item_id)
        .bind(line.storage_bin_id)
        .bind(line.uom_id)
        .bind(&unit.uom_code)
        .bind(&unit.uom_name)
        .bind(unit.factor)
        .bind(line.qty)
        .bind(line.lot_code.as_deref())
        .bind(line.vendor_lot_id)
        .bind(line.lot_status.as_str())
        .bind(line.unit_cost_vnd)
        .bind(line.notes.as_deref())
        .bind(line.package_count)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

// ---------------------------------------------------------------- ghi sổ

/// Dòng đọc lúc ghi sổ.
#[derive(sqlx::FromRow)]
struct PostLine {
    id: Uuid,
    line_no: i32,
    item_id: Uuid,
    storage_bin_id: Uuid,
    qty_base: Decimal,
    lot_code: Option<String>,
    vendor_lot_id: Option<Uuid>,
    lot_status: String,
    unit_cost_vnd: Decimal,
    package_count: Option<i32>,
}

/// Dòng đầu tiên mang mã lô: các dòng sau cùng mã phải khớp.
struct LotGroup {
    line_no: i32,
    item_id: Uuid,
    lot_status: LotStatus,
    vendor_lot_id: Option<Uuid>,
    unit_cost_vnd: Decimal,
}

/// Các dòng cùng mã lô gộp thành một lô: phải cùng hàng, giá vốn, trạng thái, lô NCC.
fn check_groups(lines: &[(PostLine, LotStatus)]) -> Vec<(i32, OpeningLineRejection)> {
    let mut groups: HashMap<&str, LotGroup> = HashMap::new();
    let mut rejected = Vec::new();
    for (line, status) in lines {
        let Some(code) = line.lot_code.as_deref() else {
            continue;
        };
        let Some(first) = groups.get(code) else {
            groups.insert(
                code,
                LotGroup {
                    line_no: line.line_no,
                    item_id: line.item_id,
                    lot_status: *status,
                    vendor_lot_id: line.vendor_lot_id,
                    unit_cost_vnd: line.unit_cost_vnd,
                },
            );
            continue;
        };
        if first.item_id != line.item_id {
            rejected.push((line.line_no, OpeningLineRejection::LotCodeOtherItem));
        } else if first.lot_status != *status
            || first.vendor_lot_id != line.vendor_lot_id
            || first.unit_cost_vnd != line.unit_cost_vnd
        {
            rejected.push((
                line.line_no,
                OpeningLineRejection::LotMismatch(first.line_no),
            ));
        }
    }
    rejected
}

impl StockOpeningRepo for PgStockOpeningRepo {
    async fn list(
        &self,
        filter: &StockOpeningFilter,
        page: PageRequest,
    ) -> Result<Paged<StockOpeningRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new("SELECT count(*) FROM stock_openings o");
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_OPENING);
        push_filters(&mut rows, filter);
        rows.push(opening_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<OpeningRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(StockOpeningRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<StockOpeningDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn create(
        &self,
        opening: NewStockOpening,
        actor: &str,
    ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;

        // Kiểm tra hết các dòng trước khi lấy số phiếu, báo mọi dòng sai một lần.
        let inputs: Vec<LineInput> = (1..)
            .zip(&opening.lines)
            .map(|(line_no, l)| LineInput {
                line_no,
                item_id: l.item_id,
                bin_id: l.storage_bin_id,
                lot_status: l.lot_status,
                vendor_lot_id: l.vendor_lot_id,
                lot_code: l.lot_code.as_deref(),
            })
            .collect();
        let mut rejected = check_lines(&mut tx, &inputs, false).await?.rejected;
        let bad: HashSet<i32> = rejected.iter().map(|(no, _)| *no).collect();
        let mut units = Vec::with_capacity(opening.lines.len());
        for (line_no, line) in (1..).zip(&opening.lines) {
            if bad.contains(&line_no) {
                continue;
            }
            match resolve_unit(&mut tx, line.item_id, line.uom_id).await? {
                Ok(unit) => units.push(unit),
                Err(r) => rejected.push((line_no, unit_rejection(r))),
            }
        }
        if !rejected.is_empty() {
            rejected.sort_by_key(|(no, _)| *no);
            return Ok(OpeningWrite::LinesRejected(rejected));
        }

        let number = next_document_number(&mut tx, DOC_TYPE)
            .await
            .map_err(map_sqlx_error)?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_openings (opening_number, opening_date, notes, created_by) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(&number)
        .bind(opening.opening_date)
        .bind(opening.notes.as_deref())
        .bind(opening.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        for ((line_no, line), unit) in (1..).zip(&opening.lines).zip(&units) {
            insert_line(&mut tx, id, line_no, line, unit).await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OpeningWrite::Done(detail))
    }

    async fn update(
        &self,
        id: Uuid,
        patch: StockOpeningPatch,
        actor: &str,
    ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_opening(&mut tx, id).await? else {
            return Ok(OpeningWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(OpeningWrite::WrongStatus(locked.status));
        }
        sqlx::query(
            "UPDATE stock_openings SET opening_date = COALESCE($2, opening_date), \
             notes = CASE WHEN $3 THEN $4 ELSE notes END WHERE id = $1",
        )
        .bind(id)
        .bind(patch.opening_date)
        .bind(patch.notes.is_some())
        .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OpeningWrite::Done(detail))
    }

    async fn delete(&self, id: Uuid, actor: &str) -> Result<OpeningWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_opening(&mut tx, id).await? else {
            return Ok(OpeningWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(OpeningWrite::WrongStatus(locked.status));
        }
        for sql in [
            "DELETE FROM stock_opening_lines WHERE opening_id = $1",
            "DELETE FROM stock_openings WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OpeningWrite::Done(()))
    }

    async fn add_line(
        &self,
        opening_id: Uuid,
        line: NewOpeningLine,
        actor: &str,
    ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_opening(&mut tx, opening_id).await? else {
            return Ok(OpeningWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(OpeningWrite::WrongStatus(locked.status));
        }
        // Phiếu đã khoá → không có dòng nào chen vào giữa lúc tính và lúc ghi.
        let line_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(line_no), 0) + 1 FROM stock_opening_lines WHERE opening_id = $1",
        )
        .bind(opening_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let unit = match resolve_new_line(&mut tx, line_no, &line).await? {
            Ok(unit) => unit,
            Err(r) => return Ok(OpeningWrite::LinesRejected(vec![(line_no, r)])),
        };
        insert_line(&mut tx, opening_id, line_no, &line, &unit).await?;

        let detail = refetch(&mut tx, opening_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OpeningWrite::Done(detail))
    }

    async fn update_line(
        &self,
        opening_id: Uuid,
        line_id: Uuid,
        patch: OpeningLinePatch,
        actor: &str,
    ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_opening(&mut tx, opening_id).await? else {
            return Ok(OpeningWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(OpeningWrite::WrongStatus(locked.status));
        }
        #[allow(clippy::type_complexity)]
        let current: Option<(i32, Uuid, Uuid, String, Option<Uuid>, Option<String>)> =
            sqlx::query_as(
                "SELECT line_no, item_id, storage_bin_id, lot_status, vendor_lot_id, lot_code \
                 FROM stock_opening_lines WHERE id = $2 AND opening_id = $1",
            )
            .bind(opening_id)
            .bind(line_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let Some((line_no, item_id, bin_id, status, vendor_lot_id, lot_code)) = current else {
            return Ok(OpeningWrite::LineNotFound);
        };

        // Kiểm tra dòng sau khi áp patch: đổi trạng thái lô có thể làm vị trí cũ không hợp lệ.
        let lot_code = patch.lot_code.clone().unwrap_or(lot_code);
        let input = LineInput {
            line_no,
            item_id,
            bin_id: patch.storage_bin_id.unwrap_or(bin_id),
            lot_status: match patch.lot_status {
                Some(s) => s,
                None => LotStatus::from_str(&status)?,
            },
            vendor_lot_id: patch.vendor_lot_id.unwrap_or(vendor_lot_id),
            lot_code: lot_code.as_deref(),
        };
        let checks = check_lines(&mut tx, &[input], false).await?;
        if !checks.rejected.is_empty() {
            return Ok(OpeningWrite::LinesRejected(checks.rejected));
        }
        let unit = match patch.uom_id {
            None => None,
            Some(uom_id) => match resolve_unit(&mut tx, item_id, uom_id).await? {
                Ok(unit) => Some(unit),
                Err(r) => {
                    return Ok(OpeningWrite::LinesRejected(vec![(
                        line_no,
                        unit_rejection(r),
                    )]));
                }
            },
        };

        sqlx::query(UPDATE_LINE)
            .bind(opening_id)
            .bind(line_id)
            .bind(patch.storage_bin_id)
            .bind(patch.uom_id)
            .bind(unit.as_ref().map(|u| u.uom_code.as_str()))
            .bind(unit.as_ref().map(|u| u.uom_name.as_str()))
            .bind(unit.as_ref().map(|u| u.factor))
            .bind(patch.qty)
            .bind(patch.lot_code.is_some())
            .bind(patch.lot_code.as_ref().and_then(|c| c.as_deref()))
            .bind(patch.vendor_lot_id.is_some())
            .bind(patch.vendor_lot_id.flatten())
            .bind(patch.lot_status.map(LotStatus::as_str))
            .bind(patch.unit_cost_vnd)
            .bind(patch.notes.is_some())
            .bind(patch.notes.as_ref().and_then(|n| n.as_deref()))
            .bind(patch.package_count.is_some())
            .bind(patch.package_count.flatten())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let detail = refetch(&mut tx, opening_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OpeningWrite::Done(detail))
    }

    async fn delete_line(
        &self,
        opening_id: Uuid,
        line_id: Uuid,
        actor: &str,
    ) -> Result<OpeningWrite<()>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_opening(&mut tx, opening_id).await? else {
            return Ok(OpeningWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(OpeningWrite::WrongStatus(locked.status));
        }
        let deleted =
            sqlx::query("DELETE FROM stock_opening_lines WHERE id = $2 AND opening_id = $1")
                .bind(opening_id)
                .bind(line_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
        if deleted == 0 {
            return Ok(OpeningWrite::LineNotFound);
        }
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OpeningWrite::Done(()))
    }

    async fn post(
        &self,
        id: Uuid,
        user_id: Uuid,
        actor: &str,
    ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_opening(&mut tx, id).await? else {
            return Ok(OpeningWrite::NotFound);
        };
        if locked.status != StockDocStatus::Draft {
            return Ok(OpeningWrite::WrongStatus(locked.status));
        }
        let rows: Vec<PostLine> = sqlx::query_as(
            "SELECT id, line_no, item_id, storage_bin_id, qty_base, lot_code, vendor_lot_id, \
             lot_status, unit_cost_vnd, package_count FROM stock_opening_lines \
             WHERE opening_id = $1 ORDER BY line_no",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if rows.is_empty() {
            return Ok(OpeningWrite::NoLines);
        }
        let lines: Vec<(PostLine, LotStatus)> = rows
            .into_iter()
            .map(|l| {
                let status = LotStatus::from_str(&l.lot_status)?;
                Ok((l, status))
            })
            .collect::<Result<_, DomainError>>()?;

        // Kiểm tra lại mọi dòng (dữ liệu danh mục có thể đã đổi từ lúc lập phiếu) + nhóm lô.
        let inputs: Vec<LineInput> = lines
            .iter()
            .map(|(l, status)| LineInput {
                line_no: l.line_no,
                item_id: l.item_id,
                bin_id: l.storage_bin_id,
                lot_status: *status,
                vendor_lot_id: l.vendor_lot_id,
                lot_code: l.lot_code.as_deref(),
            })
            .collect();
        let checks = check_lines(&mut tx, &inputs, true).await?;
        let mut rejected = checks.rejected;
        let bad: HashSet<i32> = rejected.iter().map(|(no, _)| *no).collect();
        rejected.extend(
            check_groups(&lines)
                .into_iter()
                .filter(|(no, _)| !bad.contains(no)),
        );
        // Chia thùng theo `package_count` (lượng quá nhỏ → không chia được).
        let mut packages: HashMap<Uuid, Vec<Decimal>> = HashMap::new();
        for (line, _) in &lines {
            let Some(count) = line.package_count else {
                continue;
            };
            match split_packages(line.qty_base, count.max(0) as u32) {
                Some(parts) => {
                    packages.insert(line.id, parts);
                }
                None if !rejected.iter().any(|(no, _)| *no == line.line_no) => {
                    rejected.push((line.line_no, OpeningLineRejection::PackageCountTooHigh));
                }
                None => {}
            }
        }
        if !rejected.is_empty() {
            rejected.sort_by_key(|(no, _)| *no);
            return Ok(OpeningWrite::LinesRejected(rejected));
        }

        let at = vn_day_start(&mut tx, locked.date).await?;
        let qc_notes = format!("Tồn đầu kỳ {}", locked.number);
        let mut lot_by_code: HashMap<&str, Uuid> = HashMap::new();
        let mut moves = Vec::with_capacity(lines.len());
        let (mut line_ids, mut lot_ids) = (Vec::new(), Vec::new());
        for (line, status) in &lines {
            let lot = NewLot {
                item_id: line.item_id,
                lot_code: line.lot_code.as_deref(),
                vendor_lot_id: line.vendor_lot_id,
                status: *status,
                unit_cost_vnd: line.unit_cost_vnd,
                received_at: at,
                qc_by: user_id,
                qc_notes: (*status != LotStatus::Quarantine).then_some(qc_notes.as_str()),
                created_note: &qc_notes,
                mfg_date: None,
                expiry_date: None,
                production_order_id: None,
            };
            let lot_id = match line.lot_code.as_deref() {
                Some(code) => match lot_by_code.get(code) {
                    Some(id) => *id,
                    None => {
                        let id = match checks.reusable.get(code) {
                            Some(id) => {
                                reset_lot(&mut tx, *id, &lot).await?;
                                *id
                            }
                            None => create_lot(&mut tx, &lot).await?.0,
                        };
                        lot_by_code.insert(code, id);
                        id
                    }
                },
                None => create_lot(&mut tx, &lot).await?.0,
            };
            // Dòng cùng mã lô: STT thùng nối tiếp nhau trong lô.
            if let Some(parts) = packages.get(&line.id) {
                create_packages(&mut tx, lot_id, Some((SOURCE, line.id)), parts, user_id).await?;
            }
            line_ids.push(line.id);
            lot_ids.push(lot_id);
            moves.push(NewMovement {
                movement_type: MovementType::Opening,
                lot_id,
                bin_id: line.storage_bin_id,
                qty_base: line.qty_base,
                source_line_id: line.id,
            });
        }
        sqlx::query(
            "UPDATE stock_opening_lines ol SET lot_id = t.lot_id \
             FROM UNNEST($1::UUID[], $2::UUID[]) AS t (id, lot_id) WHERE ol.id = t.id",
        )
        .bind(&line_ids)
        .bind(&lot_ids)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        post_movements(&mut tx, SOURCE, at, user_id, &moves).await?;
        sqlx::query(
            "UPDATE stock_openings SET status = 'POSTED', posted_by = $2, posted_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if lines.iter().any(|(_, s)| *s == LotStatus::Quarantine) {
            notification::enqueue(
                &mut tx,
                &CreateNotificationJob::new(
                    NotificationType::LotQcPending,
                    NotificationEntity::StockOpening,
                    id,
                    Some(user_id),
                ),
            )
            .await?;
        }

        let detail = refetch(&mut tx, id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(OpeningWrite::Done(detail))
    }

    async fn cancel(
        &self,
        id: Uuid,
        user_id: Uuid,
        reason: String,
        actor: &str,
    ) -> Result<OpeningWrite<StockOpeningDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let Some(locked) = lock_opening(&mut tx, id).await? else {
            return Ok(OpeningWrite::NotFound);
        };
        if locked.status != StockDocStatus::Posted {
            return Ok(OpeningWrite::WrongStatus(locked.status));
        }
        let notes = format!("Huỷ phiếu {}", locked.number);
        match reverse_source(&mut tx, SOURCE, id, user_id, &notes).await? {
            Reversal::Done(_) => {}
            Reversal::BinsCounting(bins) => return Ok(OpeningWrite::BinsCounting(bins)),
            Reversal::Shortfall(short) => return Ok(OpeningWrite::Shortfall(short)),
        }
        void_packages(&mut tx, SOURCE, id, user_id, &notes).await?;
        sqlx::query(
            "UPDATE stock_openings SET status = 'CANCELLED', cancelled_by = $2, \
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
        Ok(OpeningWrite::Done(detail))
    }
}

/// Kèm một dòng "khởi tạo lại" (`from = None`) trong hồ sơ QC.
async fn reset_lot(conn: &mut PgConnection, id: Uuid, lot: &NewLot<'_>) -> Result<(), RepoError> {
    sqlx::query(RESET_LOT)
        .bind(id)
        .bind(lot.vendor_lot_id)
        .bind(lot.status.as_str())
        .bind(lot.unit_cost_vnd)
        .bind(lot.received_at)
        .bind(lot.qc_by)
        .bind(lot.qc_notes)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    record_status_event(
        conn,
        id,
        None,
        lot.status,
        Some(lot.created_note),
        lot.qc_by,
    )
    .await
}
