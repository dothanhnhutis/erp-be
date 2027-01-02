use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        package::{
            LabelData, LabelKind, LotStatusLabel, PackageLabel, PackageRecord, PackageScan,
            PackageStatus, PrintedLabel, ScanTarget, ScannedOrder, split_packages,
        },
        production::{ProductionOrderStatus, ProductionType},
        purchase_order::UserRef,
        stock::{LotStatus, StockBinRef},
    },
    errors::DomainError,
    repositories::{
        RepoError,
        package::{LabelWrite, PackagePlan, PackageRepo, PackageWrite},
    },
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{
    ITEM_COLUMNS, ItemCols, fetch_bins, ledger::create_packages, lot::fetch_detail, partial_date,
    user_ref,
};
use crate::{
    persistence::error::map_sqlx_error, postgres::tx::begin_as, repositories::catalog::count,
};

static FIND_ITEM: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {ITEM_COLUMNS} FROM items i JOIN uoms bu ON bu.id = i.base_uom_id \
         WHERE i.code = $1"
    )
});

#[derive(Clone)]
pub struct PgPackageRepo {
    pool: PgPool,
}

impl PgPackageRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const LIST_FOR_LOT: &str = "SELECT p.id, p.package_code, p.lot_id, p.seq_no, p.qty_base, \
     p.status, p.voided_at, p.void_reason, p.created_at, p.updated_at, \
     u.id AS created_by_id, u.username AS created_by_username, u.email AS created_by_email, \
     pr.print_count, pr.last_printed_at \
     FROM packages p JOIN users u ON u.id = p.created_by \
     CROSS JOIN LATERAL (SELECT count(*) AS print_count, max(lp.printed_at) AS last_printed_at \
                         FROM label_prints lp WHERE lp.package_id = p.id) pr \
     WHERE p.lot_id = $1 ORDER BY p.seq_no";

const FIND_BY_CODE: &str = "SELECT p.id, p.package_code, p.lot_id, p.seq_no, p.qty_base, \
     p.status, p.voided_at, p.void_reason, p.created_at, p.updated_at, \
     u.id AS created_by_id, u.username AS created_by_username, u.email AS created_by_email, \
     pr.print_count, pr.last_printed_at \
     FROM packages p JOIN users u ON u.id = p.created_by \
     CROSS JOIN LATERAL (SELECT count(*) AS print_count, max(lp.printed_at) AS last_printed_at \
                         FROM label_prints lp WHERE lp.package_id = p.id) pr \
     WHERE p.package_code = $1";

const PACKAGE_LABELS: &str = "SELECT p.id, p.package_code, p.qty_base, p.status, \
     (SELECT count(*) FROM packages x WHERE x.lot_id = p.lot_id AND x.status = 'ACTIVE' \
      AND x.seq_no <= p.seq_no) AS package_index, \
     (SELECT count(*) FROM packages x WHERE x.lot_id = p.lot_id AND x.status = 'ACTIVE') \
      AS package_total, \
     l.lot_code, l.status AS lot_status, l.received_at, i.code AS item_code, \
     i.display_name AS item_name, bu.code AS base_uom_code, vl.vendor_lot_code, vl.manufacturer, \
     l.market_lot_code, \
     COALESCE(l.mfg_date, vl.mfg_date) AS mfg_date, \
     CASE WHEN l.mfg_date IS NOT NULL THEN 'DAY' ELSE vl.mfg_date_precision END \
         AS mfg_date_precision, \
     COALESCE(l.expiry_date, vl.expiry_date) AS expiry_date, \
     CASE WHEN l.expiry_date IS NOT NULL THEN 'DAY' ELSE vl.expiry_date_precision END \
         AS expiry_date_precision, \
     COALESCE(gr.gr_number, \
              (SELECT pr.receipt_number FROM production_receipts pr WHERE pr.lot_id = l.id), \
              (SELECT so.opening_number FROM stock_opening_lines sol \
                             JOIN stock_openings so ON so.id = sol.opening_id \
                             WHERE sol.lot_id = l.id \
                             ORDER BY so.status = 'CANCELLED', so.posted_at DESC LIMIT 1)) \
      AS source_number \
     FROM packages p JOIN lots l ON l.id = p.lot_id JOIN items i ON i.id = l.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id \
     LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
     LEFT JOIN goods_receipt_lines grl ON grl.lot_id = l.id \
     LEFT JOIN goods_receipts gr ON gr.id = grl.gr_id \
     WHERE p.id = ANY($1)";

const LOT_STATUS_LABELS: &str = "SELECT l.id, l.lot_code, i.code AS item_code, \
     i.display_name AS item_name, l.status, vl.vendor_lot_code, l.market_lot_code, vl.manufacturer, \
     l.received_at, bu.code AS base_uom_code, \
     COALESCE((SELECT sum(x.qty_base) FROM stock_balances x WHERE x.lot_id = l.id), 0) \
         AS qty_base, \
     COALESCE(l.mfg_date, vl.mfg_date) AS mfg_date, \
     CASE WHEN l.mfg_date IS NOT NULL THEN 'DAY' ELSE vl.mfg_date_precision END \
         AS mfg_date_precision, \
     COALESCE(l.expiry_date, vl.expiry_date) AS expiry_date, \
     CASE WHEN l.expiry_date IS NOT NULL THEN 'DAY' ELSE vl.expiry_date_precision END \
         AS expiry_date_precision, \
     COALESCE(gr.gr_number, \
              (SELECT pr.receipt_number FROM production_receipts pr WHERE pr.lot_id = l.id), \
              (SELECT so.opening_number FROM stock_opening_lines sol \
                             JOIN stock_openings so ON so.id = sol.opening_id \
                             WHERE sol.lot_id = l.id \
                             ORDER BY so.status = 'CANCELLED', so.posted_at DESC LIMIT 1)) \
      AS source_number, \
     e.created_at AS status_at, u.id AS status_by_id, u.username AS status_by_username, \
     u.email AS status_by_email \
     FROM lots l JOIN items i ON i.id = l.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id \
     LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
     LEFT JOIN goods_receipt_lines grl ON grl.lot_id = l.id \
     LEFT JOIN goods_receipts gr ON gr.id = grl.gr_id \
     LEFT JOIN LATERAL (SELECT e.created_at, e.created_by FROM lot_status_events e \
                        WHERE e.lot_id = l.id AND e.to_status = l.status \
                        ORDER BY e.created_at DESC, e.id DESC LIMIT 1) e ON TRUE \
     LEFT JOIN users u ON u.id = e.created_by \
     WHERE l.id = ANY($1)";

const INSERT_PRINTS: &str = "INSERT INTO label_prints (label_kind, package_id, lot_id, \
     storage_bin_id, lot_status, copies, is_reprint, reason, printed_by) \
     SELECT $1, CASE WHEN $1 = 'PACKAGE' THEN t.id END, \
            CASE WHEN $1 = 'LOT_STATUS' THEN t.id END, \
            CASE WHEN $1 = 'BIN' THEN t.id END, \
            t.lot_status, $4, t.reprint, $5, $6 \
     FROM UNNEST($2::UUID[], $3::BOOLEAN[], $7::VARCHAR[]) AS t (id, reprint, lot_status) \
     RETURNING id, COALESCE(package_id, lot_id, storage_bin_id)";

#[derive(sqlx::FromRow)]
struct PackageRow {
    id: Uuid,
    package_code: String,
    lot_id: Uuid,
    seq_no: i32,
    qty_base: Decimal,
    status: String,
    voided_at: Option<DateTime<Utc>>,
    void_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    created_by_id: Uuid,
    created_by_username: Option<String>,
    created_by_email: String,
    print_count: i64,
    last_printed_at: Option<DateTime<Utc>>,
}

impl TryFrom<PackageRow> for PackageRecord {
    type Error = DomainError;
    fn try_from(r: PackageRow) -> Result<Self, Self::Error> {
        Ok(PackageRecord {
            id: r.id,
            package_code: r.package_code,
            lot_id: r.lot_id,
            seq_no: r.seq_no,
            qty_base: r.qty_base,
            status: PackageStatus::from_str(&r.status)?,
            print_count: count(r.print_count),
            last_printed_at: r.last_printed_at,
            created_by: UserRef {
                id: r.created_by_id,
                username: r.created_by_username,
                email: r.created_by_email,
            },
            voided_at: r.voided_at,
            void_reason: r.void_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct PackageLabelRow {
    id: Uuid,
    package_code: String,
    qty_base: Decimal,
    status: String,
    package_index: i64,
    package_total: i64,
    lot_code: String,
    lot_status: String,
    received_at: DateTime<Utc>,
    item_code: String,
    item_name: String,
    base_uom_code: String,
    vendor_lot_code: Option<String>,
    market_lot_code: Option<String>,
    manufacturer: Option<String>,
    mfg_date: Option<NaiveDate>,
    mfg_date_precision: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    source_number: Option<String>,
}

#[derive(sqlx::FromRow)]
struct LotStatusLabelRow {
    id: Uuid,
    lot_code: String,
    item_code: String,
    item_name: String,
    status: String,
    qty_base: Decimal,
    base_uom_code: String,
    received_at: DateTime<Utc>,
    vendor_lot_code: Option<String>,
    market_lot_code: Option<String>,
    manufacturer: Option<String>,
    mfg_date: Option<NaiveDate>,
    mfg_date_precision: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    source_number: Option<String>,
    status_at: Option<DateTime<Utc>>,
    status_by_id: Option<Uuid>,
    status_by_username: Option<String>,
    status_by_email: Option<String>,
}

async fn list(conn: &mut PgConnection, lot_id: Uuid) -> Result<Vec<PackageRecord>, RepoError> {
    let rows: Vec<PackageRow> = sqlx::query_as(LIST_FOR_LOT)
        .bind(lot_id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    rows.into_iter()
        .map(|r| PackageRecord::try_from(r).map_err(RepoError::from))
        .collect()
}

async fn lock_targets(conn: &mut PgConnection, ids: &[Uuid]) -> Result<(), RepoError> {
    let mut sorted = ids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    for id in sorted {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('label:' || $1::TEXT, 0))")
            .bind(id)
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    }
    Ok(())
}

fn bin_path(b: &StockBinRef) -> String {
    format!("{}/{}/{}", b.location.code, b.zone.code, b.code)
}

fn missing(ids: &[Uuid], found: &HashSet<Uuid>) -> Vec<Uuid> {
    ids.iter()
        .filter(|id| !found.contains(id))
        .copied()
        .collect()
}

impl PackageRepo for PgPackageRepo {
    async fn list_for_lot(&self, lot_id: Uuid) -> Result<Option<Vec<PackageRecord>>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM lots WHERE id = $1)")
            .bind(lot_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        if !exists {
            return Ok(None);
        }
        list(&mut conn, lot_id).await.map(Some)
    }

    async fn scan(&self, package_code: &str) -> Result<Option<PackageScan>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let row: Option<PackageRow> = sqlx::query_as(FIND_BY_CODE)
            .bind(package_code)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let package = PackageRecord::try_from(row)?;
        let lot = fetch_detail(&mut conn, package.lot_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        Ok(Some(PackageScan { package, lot }))
    }

    async fn resolve(&self, code: &str) -> Result<Option<ScanTarget>, RepoError> {
        if let Some(scan) = self.scan(code).await? {
            return Ok(Some(ScanTarget::Package(Box::new(scan))));
        }
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        let lot_id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM lots WHERE lot_code = $1")
            .bind(code)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        if let Some(lot_id) = lot_id {
            let lot = fetch_detail(&mut conn, lot_id)
                .await?
                .ok_or(RepoError::NotFound)?;
            return Ok(Some(ScanTarget::Lot(Box::new(lot))));
        }
        if let [location, zone, bin] = code.split('/').collect::<Vec<_>>()[..] {
            let bin_id: Option<Uuid> = sqlx::query_scalar(
                "SELECT sb.id FROM storage_bins sb \
                 JOIN warehouse_zones z ON z.id = sb.zone_id \
                 JOIN locations lo ON lo.id = z.location_id \
                 WHERE lo.code = $1 AND z.code = $2 AND sb.code = $3",
            )
            .bind(location)
            .bind(zone)
            .bind(bin)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
            if let Some(bin_id) = bin_id
                && let Some(bin) = fetch_bins(&mut conn, &[bin_id]).await?.remove(&bin_id)
            {
                return Ok(Some(ScanTarget::Bin(bin)));
            }
        }
        let item: Option<ItemCols> = sqlx::query_as(FIND_ITEM.as_str())
            .bind(code)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        if let Some(item) = item {
            return Ok(Some(ScanTarget::Item(item.try_into()?)));
        }
        let order: Option<(Uuid, String, String, String, String)> = sqlx::query_as(
            "SELECT id, order_number, batch_no, production_type, status \
             FROM production_orders WHERE order_number = $1",
        )
        .bind(code)
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        order
            .map(|(id, order_number, batch_no, production_type, status)| {
                Ok(ScanTarget::Order(ScannedOrder {
                    id,
                    order_number,
                    batch_no,
                    production_type: ProductionType::from_str(&production_type)?,
                    status: ProductionOrderStatus::from_str(&status)?,
                }))
            })
            .transpose()
    }

    async fn replace(
        &self,
        lot_id: Uuid,
        plan: PackagePlan,
        user_id: Uuid,
        actor: &str,
    ) -> Result<PackageWrite<Vec<PackageRecord>>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM lots WHERE id = $1 FOR UPDATE")
                .bind(lot_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        if found.is_none() {
            return Ok(PackageWrite::NotFound);
        }
        sqlx::query(
            "SELECT id FROM packages WHERE lot_id = $1 AND status = 'ACTIVE' ORDER BY id \
             FOR UPDATE",
        )
        .bind(lot_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let printed: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM label_prints lp JOIN packages p ON p.id = lp.package_id \
             WHERE p.lot_id = $1 AND p.status = 'ACTIVE')",
        )
        .bind(lot_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if printed {
            return Ok(PackageWrite::AlreadyPrinted);
        }
        let counted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM stock_count_packages cp \
             JOIN packages p ON p.id = cp.package_id \
             WHERE p.lot_id = $1 AND p.status = 'ACTIVE')",
        )
        .bind(lot_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if counted {
            return Ok(PackageWrite::AlreadyCounted);
        }
        let received: Decimal = sqlx::query_scalar(
            "SELECT COALESCE(sum(qty_base), 0) FROM inventory_movements \
             WHERE lot_id = $1 AND movement_type IN ('OPENING', 'RECEIPT', 'PRODUCTION_IN')",
        )
        .bind(lot_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        if received <= Decimal::ZERO {
            return Ok(PackageWrite::NotReceived);
        }
        let parts = match plan {
            PackagePlan::Count(n) => match split_packages(received, n) {
                Some(parts) => parts,
                None => return Ok(PackageWrite::CannotSplit),
            },
            PackagePlan::Quantities(parts) => {
                if parts.iter().copied().sum::<Decimal>() != received {
                    return Ok(PackageWrite::TotalMismatch {
                        expected: received.normalize(),
                    });
                }
                parts
            }
        };
        sqlx::query("DELETE FROM packages WHERE lot_id = $1 AND status = 'ACTIVE'")
            .bind(lot_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        create_packages(&mut tx, lot_id, None, &parts, user_id).await?;
        let packages = list(&mut tx, lot_id).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(PackageWrite::Done(packages))
    }

    async fn print(
        &self,
        kind: LabelKind,
        ids: &[Uuid],
        copies: i32,
        reason: Option<String>,
        user_id: Uuid,
    ) -> Result<LabelWrite<Vec<PrintedLabel>>, RepoError> {
        let mut tx = begin_as(&self.pool, &user_id.to_string())
            .await
            .map_err(map_sqlx_error)?;
        lock_targets(&mut tx, ids).await?;

        let mut labels: HashMap<Uuid, (LabelData, String, bool, Option<LotStatus>)> =
            HashMap::new();
        match kind {
            LabelKind::Package => {
                sqlx::query(
                    "SELECT id FROM lots WHERE id IN (SELECT lot_id FROM packages \
                     WHERE id = ANY($1)) ORDER BY id FOR SHARE",
                )
                .bind(ids)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
                sqlx::query("SELECT id FROM packages WHERE id = ANY($1) ORDER BY id FOR SHARE")
                    .bind(ids)
                    .execute(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
                let rows: Vec<PackageLabelRow> = sqlx::query_as(PACKAGE_LABELS)
                    .bind(ids)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
                let found: HashSet<Uuid> = rows.iter().map(|r| r.id).collect();
                let absent = missing(ids, &found);
                if !absent.is_empty() {
                    return Ok(LabelWrite::NotFound(absent));
                }
                let mut void: Vec<String> = rows
                    .iter()
                    .filter(|r| r.status == PackageStatus::Void.as_str())
                    .map(|r| r.package_code.clone())
                    .collect();
                if !void.is_empty() {
                    void.sort();
                    return Ok(LabelWrite::PackagesVoid(void));
                }
                let printed: HashSet<Uuid> = sqlx::query_scalar(
                    "SELECT DISTINCT package_id FROM label_prints WHERE package_id = ANY($1)",
                )
                .bind(ids)
                .fetch_all(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .into_iter()
                .collect();
                for r in rows {
                    let name = r.package_code.clone();
                    let data = PackageLabel {
                        package_code: r.package_code,
                        package_index: count(r.package_index),
                        package_total: count(r.package_total),
                        qty_base: r.qty_base,
                        base_uom_code: r.base_uom_code,
                        item_code: r.item_code,
                        item_name: r.item_name,
                        lot_code: r.lot_code,
                        lot_status: LotStatus::from_str(&r.lot_status)?,
                        vendor_lot_code: r.vendor_lot_code,
                        market_lot_code: r.market_lot_code,
                        manufacturer: r.manufacturer,
                        mfg: partial_date(r.mfg_date, r.mfg_date_precision.as_deref())?,
                        expiry: partial_date(r.expiry_date, r.expiry_date_precision.as_deref())?,
                        source_number: r.source_number,
                        received_at: r.received_at,
                    };
                    labels.insert(
                        r.id,
                        (
                            LabelData::Package(data),
                            name,
                            printed.contains(&r.id),
                            None,
                        ),
                    );
                }
            }
            LabelKind::LotStatus => {
                sqlx::query("SELECT id FROM lots WHERE id = ANY($1) ORDER BY id FOR SHARE")
                    .bind(ids)
                    .execute(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
                let rows: Vec<LotStatusLabelRow> = sqlx::query_as(LOT_STATUS_LABELS)
                    .bind(ids)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(map_sqlx_error)?;
                let found: HashSet<Uuid> = rows.iter().map(|r| r.id).collect();
                let absent = missing(ids, &found);
                if !absent.is_empty() {
                    return Ok(LabelWrite::NotFound(absent));
                }
                let printed: HashSet<(Uuid, String)> = sqlx::query_as(
                    "SELECT DISTINCT lot_id, lot_status FROM label_prints \
                     WHERE lot_id = ANY($1)",
                )
                .bind(ids)
                .fetch_all(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .into_iter()
                .collect();
                for r in rows {
                    let status = LotStatus::from_str(&r.status)?;
                    let reprint = printed.contains(&(r.id, r.status.clone()));
                    let name = format!("{} ({})", r.lot_code, r.status);
                    let data = LotStatusLabel {
                        lot_code: r.lot_code,
                        item_code: r.item_code,
                        item_name: r.item_name,
                        status,
                        status_at: r.status_at,
                        status_by: user_ref(
                            r.status_by_id,
                            r.status_by_username,
                            r.status_by_email,
                        ),
                        vendor_lot_code: r.vendor_lot_code,
                        market_lot_code: r.market_lot_code,
                        qty_base: r.qty_base,
                        base_uom_code: r.base_uom_code,
                        manufacturer: r.manufacturer,
                        mfg: partial_date(r.mfg_date, r.mfg_date_precision.as_deref())?,
                        source_number: r.source_number,
                        received_at: r.received_at,
                        expiry: partial_date(r.expiry_date, r.expiry_date_precision.as_deref())?,
                    };
                    labels.insert(
                        r.id,
                        (LabelData::LotStatus(data), name, reprint, Some(status)),
                    );
                }
            }
            LabelKind::Bin => {
                let bins = fetch_bins(&mut tx, ids).await?;
                let found: HashSet<Uuid> = bins.keys().copied().collect();
                let absent = missing(ids, &found);
                if !absent.is_empty() {
                    return Ok(LabelWrite::NotFound(absent));
                }
                let printed: HashSet<Uuid> = sqlx::query_scalar(
                    "SELECT DISTINCT storage_bin_id FROM label_prints \
                     WHERE storage_bin_id = ANY($1)",
                )
                .bind(ids)
                .fetch_all(&mut *tx)
                .await
                .map_err(map_sqlx_error)?
                .into_iter()
                .collect();
                for (id, bin) in bins {
                    let name = bin_path(&bin);
                    labels.insert(id, (LabelData::Bin(bin), name, printed.contains(&id), None));
                }
            }
        }

        if reason.is_none() {
            let reprinted: Vec<String> = ids
                .iter()
                .filter_map(|id| labels.get(id).filter(|l| l.2).map(|l| l.1.clone()))
                .collect();
            if !reprinted.is_empty() {
                return Ok(LabelWrite::ReasonRequired(reprinted));
            }
        }

        let reprints: Vec<bool> = ids.iter().map(|id| labels[id].2).collect();
        let statuses: Vec<Option<&str>> = ids
            .iter()
            .map(|id| labels[id].3.map(LotStatus::as_str))
            .collect();
        let print_ids: HashMap<Uuid, Uuid> = sqlx::query_as(INSERT_PRINTS)
            .bind(kind.as_str())
            .bind(ids)
            .bind(&reprints)
            .bind(copies)
            .bind(reason.as_deref())
            .bind(user_id)
            .bind(&statuses)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .into_iter()
            .map(|(print_id, target): (Uuid, Uuid)| (target, print_id))
            .collect();
        tx.commit().await.map_err(map_sqlx_error)?;

        let printed = ids
            .iter()
            .map(|id| {
                let (data, _, is_reprint, _) = labels.remove(id).expect("đã kiểm đủ id");
                PrintedLabel {
                    print_id: print_ids[id],
                    target_id: *id,
                    is_reprint,
                    data,
                }
            })
            .collect();
        Ok(LabelWrite::Done(printed))
    }
}
