use std::{str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        lot_trace::{LotTrace, MarketLotDetail, MarketLotSummary, TraceDirection, TraceLimits},
        notification::{NotificationEntity, NotificationType},
        operation_mode::ReleaseBasis,
        purchase_order::UserRef,
        recall::LotRecall,
        stock::{
            LotBalance, LotDetail, LotRecord, LotStatus, LotStatusEvent, LotTestStatus, QcAction,
            ReevaluationResult, StockDocKind, StockDocRef, VendorLotRef,
        },
    },
    errors::DomainError,
    outbox::CreateNotificationJob,
    pagination::{PageRequest, Paged},
    repositories::{
        RepoError,
        stock::{
            LotEditWrite, LotFilter, LotPending, LotQcWrite, LotRepo, LotSort, LotWrite,
            MarketLotFilter,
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
    BIN_COLUMNS, BinCols, ITEM_COLUMNS, ItemCols, TODAY_VN, ledger::record_status_event,
    partial_date, user_ref, vendor_ref,
};
use crate::{
    persistence::error::map_sqlx_error,
    postgres::{
        query::{Where, order_by, push_contains_any},
        tx::begin_as,
    },
    repositories::{catalog::count, notification, operation_mode::operation_mode},
};

#[derive(Clone)]
pub struct PgLotRepo {
    pool: PgPool,
}

impl PgLotRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub(crate) fn pool(&self) -> &PgPool {
        &self.pool
    }
}

const LOT_FROM: &str = "FROM lots l \
     JOIN items i ON i.id = l.item_id \
     JOIN uoms bu ON bu.id = i.base_uom_id \
     LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id \
     LEFT JOIN vendors lv ON lv.id = vl.vendor_id \
     LEFT JOIN users ru ON ru.id = l.released_by \
     LEFT JOIN users ju ON ju.id = l.rejected_by \
     LEFT JOIN LATERAL (SELECT sum(x.qty_base) AS qty_base FROM stock_balances x \
                        WHERE x.lot_id = l.id) stk ON TRUE \
     LEFT JOIN goods_receipt_lines grl ON grl.lot_id = l.id \
     LEFT JOIN goods_receipts gr ON gr.id = grl.gr_id \
     LEFT JOIN production_receipts pr ON pr.lot_id = l.id \
     LEFT JOIN LATERAL (SELECT so.id, so.opening_number FROM stock_opening_lines sol \
                        JOIN stock_openings so ON so.id = sol.opening_id \
                        WHERE sol.lot_id = l.id \
                        ORDER BY so.status = 'CANCELLED', so.posted_at DESC, sol.id \
                        LIMIT 1) ob ON TRUE";

static SELECT_LOTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT l.id, l.lot_code, l.status, l.unit_cost_vnd, l.received_at, l.released_at, \
         l.rejected_at, l.qc_notes, l.retest_date, l.created_at, l.updated_at, \
         ru.id AS released_by_id, ru.username AS released_by_username, \
         ru.email AS released_by_email, \
         ju.id AS rejected_by_id, ju.username AS rejected_by_username, \
         ju.email AS rejected_by_email, \
         vl.id AS vendor_lot_id, vl.vendor_lot_code, vl.manufacturer, vl.origin, vl.mfg_date, \
         vl.mfg_date_precision, vl.expiry_date AS vendor_expiry_date, \
         vl.expiry_date_precision AS vendor_expiry_date_precision, \
         COALESCE(l.expiry_date, vl.expiry_date) AS expiry_date, \
         CASE WHEN l.expiry_date IS NOT NULL THEN 'DAY' ELSE vl.expiry_date_precision END \
             AS expiry_date_precision, \
         l.mfg_date AS own_mfg_date, l.production_order_id, l.market_lot_code, \
         l.expiry_extended, \
         CASE WHEN l.released_at IS NOT NULL THEN COALESCE(l.release_basis, 'WAREHOUSE') END \
             AS release_basis, \
         {missing_coa} AS missing_coa, {needs_test} AS needs_test, \
         lot_test_result(l.id) AS test_result, \
         CASE WHEN l.production_order_id IS NULL THEN FALSE \
              ELSE lot_open_expired_input(l.id) END AS open_expired_input, \
         vl.coa_file_id IS NOT NULL AS has_coa, \
         lv.id AS vendor_id, lv.code AS vendor_code, lv.name AS vendor_name, \
         lv.is_active AS vendor_is_active, \
         COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= {TODAY_VN}, FALSE) AS is_expired, \
         COALESCE(stk.qty_base, 0) AS qty_base, \
         CASE WHEN gr.id IS NOT NULL THEN 'GOODS_RECEIPT' \
              WHEN pr.id IS NOT NULL THEN 'PRODUCTION_RECEIPT' \
              WHEN ob.id IS NOT NULL THEN 'OPENING' END AS source_kind, \
         COALESCE(gr.id, pr.id, ob.id) AS source_id, \
         COALESCE(gr.gr_number, pr.receipt_number, ob.opening_number) AS source_number, \
         CASE WHEN gr.id IS NULL THEN pr.production_order_id END AS source_order_id, \
         {ITEM_COLUMNS} {LOT_FROM}",
        missing_coa = MISSING_COA,
        needs_test = NEEDS_TEST,
    )
});

const MISSING_COA: &str = "(i.is_lot_managed AND l.status <> 'REJECTED' \
     AND i.item_type NOT IN ('SEMI_FINISHED', 'FINISHED_GOOD') AND vl.coa_file_id IS NULL)";

const NEEDS_TEST: &str = "(i.item_type = 'FINISHED_GOOD' AND l.status <> 'REJECTED')";

pub(crate) fn pending_condition(pending: LotPending) -> String {
    match pending {
        LotPending::MissingCoa => MISSING_COA.to_owned(),
        LotPending::Untested => format!("({NEEDS_TEST} AND lot_test_result(l.id) IS NULL)"),
        LotPending::ExpiredInUse => "EXISTS (SELECT 1 FROM stock_issue_lines xl \
             JOIN stock_issues xi ON xi.id = xl.issue_id AND xi.status = 'POSTED' \
             WHERE xl.lot_id = l.id AND xl.expired_use_at IS NOT NULL \
               AND NOT EXISTS (SELECT 1 FROM lot_reevaluations xr \
                               WHERE xr.lot_id = l.id AND xr.result = 'PASS' \
                                 AND xr.created_at >= xl.expired_use_at))"
            .to_owned(),
        LotPending::SaleBlocked => "(l.production_order_id IS NOT NULL \
             AND l.status <> 'REJECTED' AND lot_sale_blocked(l.id))"
            .to_owned(),
        LotPending::WarehouseAccepted => "(l.status IN ('RELEASED', 'RETEST') \
             AND COALESCE(l.release_basis, 'WAREHOUSE') = 'WAREHOUSE')"
            .to_owned(),
    }
}

static SELECT_LOT_BALANCES: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT sbal.qty_base, round(sbal.qty_base * l.unit_cost_vnd, 2) AS value_vnd, \
         sbal.updated_at, {BIN_COLUMNS} \
         FROM stock_balances sbal \
         JOIN lots l ON l.id = sbal.lot_id \
         JOIN storage_bins sb ON sb.id = sbal.storage_bin_id \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE sbal.lot_id = $1 AND sbal.qty_base > 0 \
         ORDER BY lo.code, z.code, sb.code"
    )
});

#[derive(sqlx::FromRow)]
struct LotRow {
    id: Uuid,
    lot_code: String,
    status: String,
    unit_cost_vnd: Decimal,
    received_at: DateTime<Utc>,
    released_at: Option<DateTime<Utc>>,
    rejected_at: Option<DateTime<Utc>>,
    qc_notes: Option<String>,
    retest_date: Option<NaiveDate>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    released_by_id: Option<Uuid>,
    released_by_username: Option<String>,
    released_by_email: Option<String>,
    rejected_by_id: Option<Uuid>,
    rejected_by_username: Option<String>,
    rejected_by_email: Option<String>,
    vendor_lot_id: Option<Uuid>,
    vendor_lot_code: Option<String>,
    manufacturer: Option<String>,
    origin: Option<String>,
    mfg_date: Option<NaiveDate>,
    mfg_date_precision: Option<String>,
    vendor_expiry_date: Option<NaiveDate>,
    vendor_expiry_date_precision: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    own_mfg_date: Option<NaiveDate>,
    production_order_id: Option<Uuid>,
    market_lot_code: Option<String>,
    expiry_extended: bool,
    release_basis: Option<String>,
    missing_coa: bool,
    needs_test: bool,
    test_result: Option<String>,
    open_expired_input: bool,
    has_coa: Option<bool>,
    vendor_id: Option<Uuid>,
    vendor_code: Option<String>,
    vendor_name: Option<String>,
    vendor_is_active: Option<bool>,
    is_expired: bool,
    qty_base: Decimal,
    source_kind: Option<String>,
    source_id: Option<Uuid>,
    source_number: Option<String>,
    source_order_id: Option<Uuid>,
    #[sqlx(flatten)]
    item: ItemCols,
}

impl TryFrom<LotRow> for LotRecord {
    type Error = DomainError;
    fn try_from(r: LotRow) -> Result<Self, Self::Error> {
        let expiry = partial_date(r.expiry_date, r.expiry_date_precision.as_deref())?;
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
                origin: r.origin,
                mfg: partial_date(r.mfg_date, r.mfg_date_precision.as_deref())?,
                expiry: partial_date(
                    r.vendor_expiry_date,
                    r.vendor_expiry_date_precision.as_deref(),
                )?,
                has_coa: r.has_coa.unwrap_or(false),
            }),
            _ => None,
        };
        let source = match (r.source_kind, r.source_id, r.source_number) {
            (Some(kind), Some(id), Some(number)) => Some(StockDocRef {
                kind: StockDocKind::from_str(&kind)?,
                id,
                number,
                production_order_id: r.source_order_id,
            }),
            _ => None,
        };
        let test_result = r
            .test_result
            .as_deref()
            .map(ReevaluationResult::from_str)
            .transpose()?;
        Ok(LotRecord {
            id: r.id,
            lot_code: r.lot_code,
            item: r.item.try_into()?,
            vendor_lot,
            status: LotStatus::from_str(&r.status)?,
            unit_cost_vnd: r.unit_cost_vnd,
            received_at: r.received_at,
            released_at: r.released_at,
            released_by: user_ref(
                r.released_by_id,
                r.released_by_username,
                r.released_by_email,
            ),
            rejected_at: r.rejected_at,
            rejected_by: user_ref(
                r.rejected_by_id,
                r.rejected_by_username,
                r.rejected_by_email,
            ),
            qc_notes: r.qc_notes,
            retest_date: r.retest_date,
            mfg_date: r.own_mfg_date,
            expiry,
            is_expired: r.is_expired,
            expiry_extended: r.expiry_extended,
            production_order_id: r.production_order_id,
            market_lot_code: r.market_lot_code,
            qty_base: r.qty_base,
            source,
            release_basis: r
                .release_basis
                .as_deref()
                .map(ReleaseBasis::from_str)
                .transpose()?,
            missing_coa: r.missing_coa,
            test_status: LotTestStatus::of(r.needs_test, test_result),
            open_expired_input: r.open_expired_input,
            sale_blocked: r.open_expired_input && test_result != Some(ReevaluationResult::Pass),
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    }
}

const SELECT_EVENTS: &str = "SELECT e.id, e.from_status, e.to_status, e.notes, e.created_at, \
     u.id AS user_id, u.username, u.email \
     FROM lot_status_events e LEFT JOIN users u ON u.id = e.created_by \
     WHERE e.lot_id = $1 ORDER BY e.created_at, e.id";

static LOCK_FOR_QC: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT l.status, l.vendor_lot_id, i.is_lot_managed, \
         l.production_order_id IS NOT NULL AS produced, l.expiry_date, \
         COALESCE(l.expiry_date <= {TODAY_VN}, FALSE) AS expired \
         FROM lots l JOIN items i ON i.id = l.item_id WHERE l.id = $1 FOR UPDATE OF l"
    )
});

static LOCK_VENDOR_LOT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT coa_file_id IS NOT NULL, expiry_date, expiry_date_precision, \
         COALESCE(expiry_date <= {TODAY_VN}, FALSE) \
         FROM vendor_lots WHERE id = $1 FOR SHARE"
    )
});

const SET_STATUS: &str = r#"
    UPDATE lots
    SET status = $2::VARCHAR,
        retest_date = CASE WHEN $2::VARCHAR = 'RELEASED' THEN $5::DATE ELSE retest_date END,
        released_at = CASE WHEN $2::VARCHAR = 'RELEASED' THEN now() ELSE released_at END,
        released_by = CASE WHEN $2::VARCHAR = 'RELEASED' THEN $3::UUID ELSE released_by END,
        release_basis = CASE WHEN $2::VARCHAR = 'RELEASED' THEN $6::VARCHAR ELSE release_basis END,
        rejected_at = CASE WHEN $2::VARCHAR = 'REJECTED' THEN now() ELSE rejected_at END,
        rejected_by = CASE WHEN $2::VARCHAR = 'REJECTED' THEN $3::UUID ELSE rejected_by END,
        qc_notes = $4
    WHERE id = $1
"#;

#[derive(sqlx::FromRow)]
struct EventRow {
    id: Uuid,
    from_status: Option<String>,
    to_status: String,
    notes: Option<String>,
    created_at: DateTime<Utc>,
    user_id: Option<Uuid>,
    username: Option<String>,
    email: Option<String>,
}

impl TryFrom<EventRow> for LotStatusEvent {
    type Error = DomainError;
    fn try_from(r: EventRow) -> Result<Self, Self::Error> {
        Ok(LotStatusEvent {
            id: r.id,
            from_status: r
                .from_status
                .as_deref()
                .map(LotStatus::from_str)
                .transpose()?,
            to_status: LotStatus::from_str(&r.to_status)?,
            notes: r.notes,
            created_by: r.user_id.zip(r.email).map(|(id, email)| UserRef {
                id,
                username: r.username,
                email,
            }),
            created_at: r.created_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LotBalanceRow {
    qty_base: Decimal,
    value_vnd: Decimal,
    updated_at: DateTime<Utc>,
    #[sqlx(flatten)]
    bin: BinCols,
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &LotFilter) {
    let mut cond = Where::default();
    if let Some(q) = &f.q {
        push_contains_any(
            &mut cond,
            qb,
            &[
                "l.lot_code",
                "i.code",
                "i.name",
                "i.alias",
                "vl.vendor_lot_code",
                "l.market_lot_code",
            ],
            q,
        );
    }
    if let Some(item_id) = f.item_id {
        cond.next(qb).push("l.item_id = ").push_bind(item_id);
    }
    if let Some(status) = f.status {
        cond.next(qb).push("l.status = ").push_bind(status.as_str());
    }
    if let Some(vendor_lot_id) = f.vendor_lot_id {
        cond.next(qb)
            .push("l.vendor_lot_id = ")
            .push_bind(vendor_lot_id);
    }
    match f.has_stock {
        Some(true) => {
            cond.next(qb).push("COALESCE(stk.qty_base, 0) > 0");
        }
        Some(false) => {
            cond.next(qb).push("COALESCE(stk.qty_base, 0) = 0");
        }
        None => {}
    }
    if let Some(bin_type) = f.bin_type {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_balances x JOIN storage_bins xb \
                 ON xb.id = x.storage_bin_id WHERE x.lot_id = l.id AND x.qty_base > 0 \
                 AND xb.bin_type = ",
            )
            .push_bind(bin_type.as_str())
            .push(")");
    }
    if let Some(location_id) = f.location_id {
        cond.next(qb)
            .push(
                "EXISTS (SELECT 1 FROM stock_balances x JOIN storage_bins xb \
                 ON xb.id = x.storage_bin_id JOIN warehouse_zones xz ON xz.id = xb.zone_id \
                 WHERE x.lot_id = l.id AND x.qty_base > 0 AND xz.location_id = ",
            )
            .push_bind(location_id)
            .push(")");
    }
    if let Some(expired) = f.expired {
        cond.next(qb)
            .push(format!(
                "COALESCE(COALESCE(l.expiry_date, vl.expiry_date) <= {TODAY_VN}, FALSE) = "
            ))
            .push_bind(expired);
    }
    if let Some(pending) = f.pending {
        cond.next(qb).push(pending_condition(pending));
    }
}

fn lot_order_by(f: &LotFilter) -> String {
    order_by(
        &f.sort,
        |sort| match sort {
            LotSort::LotCode => ("l.lot_code", ""),
            LotSort::ItemCode => ("i.code", ""),
            LotSort::ReceivedAt => ("l.received_at", ""),
            LotSort::ExpiryDate => ("COALESCE(l.expiry_date, vl.expiry_date)", " NULLS LAST"),
            LotSort::QtyBase => ("COALESCE(stk.qty_base, 0)", ""),
        },
        "l.id",
    )
}

pub(crate) async fn fetch_lots(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<LotRecord>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_LOTS.as_str());
    qb.push(" WHERE l.id = ANY(")
        .push_bind(ids.to_vec())
        .push(")");
    let rows: Vec<LotRow> = qb
        .build_query_as()
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(LotRecord::try_from)
        .collect::<Result<_, _>>()?)
}

pub(crate) async fn fetch_detail(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LotDetail>, RepoError> {
    let mut qb = QueryBuilder::<Postgres>::new(SELECT_LOTS.as_str());
    qb.push(" WHERE l.id = ").push_bind(id);
    let row: Option<LotRow> = qb
        .build_query_as()
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let balances: Vec<LotBalanceRow> = sqlx::query_as(SELECT_LOT_BALANCES.as_str())
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let events: Vec<EventRow> = sqlx::query_as(SELECT_EVENTS)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let reevaluations = super::lot_reevaluation::fetch_reevaluations(conn, id).await?;
    let tests = super::lot_test::fetch_tests(conn, id).await?;
    Ok(Some(LotDetail {
        lot: row.try_into()?,
        balances: balances
            .into_iter()
            .map(|b| {
                Ok(LotBalance {
                    bin: b.bin.try_into()?,
                    qty_base: b.qty_base,
                    value_vnd: b.value_vnd,
                    updated_at: b.updated_at,
                })
            })
            .collect::<Result<_, DomainError>>()?,
        qc_events: events
            .into_iter()
            .map(LotStatusEvent::try_from)
            .collect::<Result<_, _>>()?,
        reevaluations,
        tests,
    }))
}

type VendorLotTarget = (String, Option<Uuid>, Uuid, Option<Uuid>, bool, bool);

impl LotRepo for PgLotRepo {
    async fn list(
        &self,
        filter: &LotFilter,
        page: PageRequest,
    ) -> Result<Paged<LotRecord>, RepoError> {
        let mut total = QueryBuilder::<Postgres>::new(format!("SELECT count(*) {LOT_FROM}"));
        push_filters(&mut total, filter);
        let total: i64 = total
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

        let mut rows = QueryBuilder::<Postgres>::new(SELECT_LOTS.as_str());
        push_filters(&mut rows, filter);
        rows.push(lot_order_by(filter))
            .push(" LIMIT ")
            .push_bind(page.limit())
            .push(" OFFSET ")
            .push_bind(page.offset());
        let items: Vec<LotRow> = rows
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(Paged {
            items: items
                .into_iter()
                .map(LotRecord::try_from)
                .collect::<Result<_, _>>()?,
            total: count(total),
        })
    }

    async fn find(&self, id: Uuid) -> Result<Option<LotDetail>, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_detail(&mut conn, id).await
    }

    async fn trace(
        &self,
        lot_id: Uuid,
        direction: TraceDirection,
    ) -> Result<Option<LotTrace>, RepoError> {
        super::trace::trace(&self.pool, lot_id, direction, TraceLimits::default()).await
    }

    async fn market_lots(
        &self,
        filter: &MarketLotFilter,
        page: PageRequest,
    ) -> Result<Paged<MarketLotSummary>, RepoError> {
        super::market_lot::list(&self.pool, filter, page).await
    }

    async fn market_lot(
        &self,
        code: &str,
        item_id: Option<Uuid>,
    ) -> Result<Option<MarketLotDetail>, RepoError> {
        super::market_lot::detail(&self.pool, code, item_id).await
    }

    async fn recall(&self, lot_id: Uuid) -> Result<Option<LotRecall>, RepoError> {
        super::recall::of_lot(&self.pool, lot_id, TraceLimits::default()).await
    }

    async fn market_lot_recall(
        &self,
        code: &str,
        item_id: Option<Uuid>,
    ) -> Result<Option<LotRecall>, RepoError> {
        super::recall::of_market_lot(&self.pool, code, item_id, TraceLimits::default()).await
    }

    async fn set_vendor_lot(
        &self,
        lot_id: Uuid,
        vendor_lot_id: Option<Uuid>,
        actor: &str,
    ) -> Result<LotWrite<LotDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let current: Option<VendorLotTarget> = sqlx::query_as(
            "SELECT l.status, l.vendor_lot_id, l.item_id, gr.vendor_id, \
                    l.production_order_id IS NOT NULL, l.expiry_extended \
             FROM lots l \
             LEFT JOIN goods_receipt_lines grl ON grl.lot_id = l.id \
             LEFT JOIN goods_receipts gr ON gr.id = grl.gr_id \
             WHERE l.id = $1 FOR UPDATE OF l",
        )
        .bind(lot_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((status, current_vendor_lot, item_id, receipt_vendor, produced, extended)) =
            current
        else {
            return Ok(LotWrite::NotFound);
        };
        if produced && vendor_lot_id.is_some() {
            return Ok(LotWrite::ProducedLot);
        }

        if current_vendor_lot != vendor_lot_id {
            if extended {
                return Ok(LotWrite::ExpiryExtended);
            }
            if current_vendor_lot.is_some()
                && LotStatus::from_str(&status)? != LotStatus::Quarantine
            {
                return Ok(LotWrite::QcDone);
            }
            if let Some(vendor_lot_id) = vendor_lot_id {
                let target: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
                    "SELECT item_id, vendor_id FROM vendor_lots WHERE id = $1 FOR SHARE",
                )
                .bind(vendor_lot_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
                let Some((target_item, target_vendor)) = target else {
                    return Ok(LotWrite::VendorLotNotFound);
                };
                if target_item != item_id {
                    return Ok(LotWrite::VendorLotOtherItem);
                }
                if let (Some(v), Some(r)) = (target_vendor, receipt_vendor)
                    && v != r
                {
                    return Ok(LotWrite::VendorLotOtherVendor);
                }
            }
            sqlx::query("UPDATE lots SET vendor_lot_id = $2 WHERE id = $1")
                .bind(lot_id)
                .bind(vendor_lot_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }

        let detail = fetch_detail(&mut tx, lot_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(LotWrite::Done(detail))
    }

    async fn change_status(
        &self,
        lot_id: Uuid,
        action: QcAction,
        user_id: Uuid,
        notes: Option<String>,
        retest_date: Option<NaiveDate>,
        actor: &str,
    ) -> Result<LotQcWrite<LotDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        type QcRow = (String, Option<Uuid>, bool, bool, Option<NaiveDate>, bool);
        let current: Option<QcRow> = sqlx::query_as(LOCK_FOR_QC.as_str())
            .bind(lot_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let Some((status, vendor_lot_id, lot_managed, produced, own_expiry, own_expired)) = current
        else {
            return Ok(LotQcWrite::NotFound);
        };
        let mode = operation_mode(&mut tx).await?;
        let from = LotStatus::from_str(&status)?;
        if !action.allowed_from(from) {
            return Ok(LotQcWrite::WrongStatus(from));
        }

        if action == QcAction::Release
            && own_expired
            && let Some(expiry) = partial_date(own_expiry, Some("DAY"))?
        {
            return Ok(LotQcWrite::Expired(expiry));
        }
        if action == QcAction::Release && !produced {
            let vendor_lot: Option<(bool, Option<NaiveDate>, Option<String>, bool)> =
                match vendor_lot_id {
                    None => None,
                    Some(id) => sqlx::query_as(LOCK_VENDOR_LOT.as_str())
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(map_sqlx_error)?,
                };
            match &vendor_lot {
                None if lot_managed => return Ok(LotQcWrite::VendorLotMissing),
                Some((false, ..)) if lot_managed && mode.release_needs_coa() => {
                    return Ok(LotQcWrite::CoaMissing);
                }
                Some((_, date, precision, true)) if own_expiry.is_none() => {
                    if let Some(expiry) = partial_date(*date, precision.as_deref())? {
                        return Ok(LotQcWrite::Expired(expiry));
                    }
                }
                _ => {}
            }
        }

        let to = action.target();
        sqlx::query(SET_STATUS)
            .bind(lot_id)
            .bind(to.as_str())
            .bind(user_id)
            .bind(notes.as_deref())
            .bind(retest_date)
            .bind(mode.manual_release_basis().as_str())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        record_status_event(&mut tx, lot_id, Some(from), to, notes.as_deref(), user_id).await?;
        let kind = match action {
            QcAction::Release => NotificationType::LotReleased,
            QcAction::Reject => NotificationType::LotRejected,
            QcAction::Hold => NotificationType::LotQcPending,
            QcAction::Retest => NotificationType::LotRetestDue,
        };
        notification::enqueue(
            &mut tx,
            &CreateNotificationJob::new(kind, NotificationEntity::Lot, lot_id, Some(user_id)),
        )
        .await?;

        let detail = fetch_detail(&mut tx, lot_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(LotQcWrite::Done(detail))
    }

    async fn set_dates(
        &self,
        lot_id: Uuid,
        mfg_date: NaiveDate,
        expiry_date: Option<NaiveDate>,
        actor: &str,
    ) -> Result<LotEditWrite<LotDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let row: Option<(Option<Uuid>, NaiveDate, Option<String>)> = sqlx::query_as(
            "SELECT l.production_order_id, \
                    (l.received_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE, o.production_type \
             FROM lots l LEFT JOIN production_orders o ON o.id = l.production_order_id \
             WHERE l.id = $1 FOR UPDATE OF l",
        )
        .bind(lot_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((order_id, received_on, production_type)) = row else {
            return Ok(LotEditWrite::NotFound);
        };
        let Some(order_id) = order_id else {
            return Ok(LotEditWrite::NotProduced);
        };
        if mfg_date > received_on {
            return Ok(LotEditWrite::MfgAfterReceived(received_on));
        }
        if let Some(e) = expiry_date {
            if e <= mfg_date {
                return Ok(LotEditWrite::ExpiryNotAfterMfg);
            }
            if production_type.as_deref() == Some("PACKAGING")
                && let Some(bulk) = crate::repositories::production::order::semi_finished_expiries(
                    &mut tx, order_id,
                )
                .await?
                .into_iter()
                .min()
                && e > bulk
            {
                return Ok(LotEditWrite::ExpiryAfterBulk(bulk));
            }
        }
        sqlx::query("UPDATE lots SET mfg_date = $2, expiry_date = $3 WHERE id = $1")
            .bind(lot_id)
            .bind(mfg_date)
            .bind(expiry_date)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let detail = fetch_detail(&mut tx, lot_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(LotEditWrite::Done(detail))
    }

    async fn set_market_lot_code(
        &self,
        lot_id: Uuid,
        market_lot_code: Option<String>,
        actor: &str,
    ) -> Result<LotEditWrite<LotDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let row: Option<(bool, bool)> = sqlx::query_as(
            "SELECT l.production_order_id IS NOT NULL, \
                    EXISTS (SELECT 1 FROM stock_issue_lines gil \
                            JOIN stock_issues gi ON gi.id = gil.issue_id \
                            WHERE gil.lot_id = l.id AND gi.issue_type = 'SALE' \
                              AND gi.status = 'POSTED') \
             FROM lots l WHERE l.id = $1 FOR UPDATE OF l",
        )
        .bind(lot_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        let Some((produced, sold)) = row else {
            return Ok(LotEditWrite::NotFound);
        };
        if !produced {
            return Ok(LotEditWrite::NotProduced);
        }
        if sold {
            return Ok(LotEditWrite::AlreadySold);
        }
        sqlx::query("UPDATE lots SET market_lot_code = $2 WHERE id = $1")
            .bind(lot_id)
            .bind(market_lot_code.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let detail = fetch_detail(&mut tx, lot_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(LotEditWrite::Done(detail))
    }

    async fn set_retest_date(
        &self,
        lot_id: Uuid,
        retest_date: Option<NaiveDate>,
        actor: &str,
    ) -> Result<LotQcWrite<LotDetail>, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM lots WHERE id = $1 FOR UPDATE")
                .bind(lot_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        let Some(status) = status else {
            return Ok(LotQcWrite::NotFound);
        };
        let status = LotStatus::from_str(&status)?;
        if status != LotStatus::Released {
            return Ok(LotQcWrite::WrongStatus(status));
        }
        sqlx::query("UPDATE lots SET retest_date = $2 WHERE id = $1")
            .bind(lot_id)
            .bind(retest_date)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let detail = fetch_detail(&mut tx, lot_id)
            .await?
            .ok_or(RepoError::NotFound)?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(LotQcWrite::Done(detail))
    }
}
