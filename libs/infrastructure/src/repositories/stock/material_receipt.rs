use std::sync::LazyLock;

use domain::{
    entities::{
        inventory_period::PeriodMonth,
        material_receipt::{
            FirstQcResult, MaterialReceiptRow, NameSource, ReceivedLot, ReportSigners,
            SIGNER_COUNT, SignerNames,
        },
    },
    errors::DomainError,
    repositories::{RepoError, material_receipt::MaterialReceiptRepo},
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::{ITEM_COLUMNS, ItemCols, partial_date, user_ref};
use crate::{persistence::error::map_sqlx_error, postgres::tx::begin_as};

const REPORT: &str = "MATERIAL_RECEIPT";

#[derive(Clone)]
pub struct PgMaterialReceiptRepo {
    pool: PgPool,
}

impl PgMaterialReceiptRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

static SELECT_ROWS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT gr.id AS receipt_id, gr.gr_number, \
         (gr.received_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE AS received_on, \
         vl.coa_name, vi.vendor_item_name, {ITEM_COLUMNS}, \
         l.id AS lot_id, l.lot_code, vl.id AS vendor_lot_id, \
         COALESCE(NULLIF(btrim(v.alias), ''), v.name, gr.seller_name, '') AS vendor_name, \
         vl.manufacturer, vl.vendor_lot_code, vl.expiry_date, vl.expiry_date_precision, \
         COALESCE(ru.code, bu.code) AS uom_code, \
         CASE WHEN ru.id IS NULL THEN grl.received_qty_base \
              ELSE round(grl.received_qty_base * bu.ratio_to_anchor / ru.ratio_to_anchor, 6) \
         END AS qty, \
         qc.to_status = 'RELEASED' AS qc_passed \
         FROM goods_receipt_lines grl \
         JOIN goods_receipts gr ON gr.id = grl.gr_id \
         JOIN items i ON i.id = grl.item_id \
         JOIN uoms bu ON bu.id = i.base_uom_id \
         LEFT JOIN uoms ru ON ru.dimension = bu.dimension \
              AND ru.code = CASE bu.dimension WHEN 'MASS' THEN 'KG' WHEN 'VOLUME' THEN 'L' END \
         LEFT JOIN vendors v ON v.id = gr.vendor_id \
         LEFT JOIN lots l ON l.id = grl.lot_id \
         LEFT JOIN vendor_lots vl ON vl.id = COALESCE(l.vendor_lot_id, grl.vendor_lot_id) \
         LEFT JOIN vendor_items vi ON vi.vendor_id = gr.vendor_id AND vi.item_id = grl.item_id \
         LEFT JOIN LATERAL (SELECT e.to_status FROM lot_status_events e \
                            WHERE e.lot_id = l.id AND e.to_status IN ('RELEASED', 'REJECTED') \
                            ORDER BY e.created_at, e.id LIMIT 1) qc ON TRUE \
         WHERE gr.status = 'POSTED' AND i.item_type IN ('RAW_MATERIAL', 'SOLVENT') \
           AND gr.received_at >= $1::DATE::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh' \
           AND gr.received_at < $2::DATE::TIMESTAMP AT TIME ZONE 'Asia/Ho_Chi_Minh' \
         ORDER BY gr.received_at, gr.gr_number, grl.line_no \
         LIMIT $3"
    )
});

const SELECT_SIGNERS: &str = "SELECT s.position, s.name, s.updated_at, u.id AS user_id, \
     u.username, u.email FROM report_signers s LEFT JOIN users u ON u.id = s.updated_by \
     WHERE s.report = $1 ORDER BY s.position";

const SAVE_SIGNERS: &str = "INSERT INTO report_signers (report, position, name, updated_by) \
     SELECT $1, n.position, n.name, $3 \
     FROM unnest($2::VARCHAR[]) WITH ORDINALITY AS n (name, position) \
     ON CONFLICT ON CONSTRAINT pk_report_signers \
     DO UPDATE SET name = EXCLUDED.name, updated_by = EXCLUDED.updated_by \
     WHERE report_signers.name <> EXCLUDED.name";

#[derive(sqlx::FromRow)]
struct Row {
    receipt_id: Uuid,
    gr_number: String,
    received_on: NaiveDate,
    coa_name: Option<String>,
    vendor_item_name: Option<String>,
    #[sqlx(flatten)]
    item: ItemCols,
    lot_id: Option<Uuid>,
    lot_code: Option<String>,
    vendor_lot_id: Option<Uuid>,
    vendor_name: String,
    manufacturer: Option<String>,
    vendor_lot_code: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    uom_code: String,
    qty: Decimal,
    qc_passed: Option<bool>,
}

impl TryFrom<Row> for MaterialReceiptRow {
    type Error = DomainError;
    fn try_from(r: Row) -> Result<Self, Self::Error> {
        let item: domain::entities::item::ItemRef = r.item.try_into()?;
        let (name, name_source) = match (r.coa_name, r.vendor_item_name) {
            (Some(name), _) => (name, NameSource::Coa),
            (None, Some(name)) => (name, NameSource::VendorItem),
            (None, None) => (item.name.clone(), NameSource::Item),
        };
        Ok(Self {
            receipt_id: r.receipt_id,
            gr_number: r.gr_number,
            received_on: r.received_on,
            name,
            name_source,
            item,
            lot: r
                .lot_id
                .zip(r.lot_code)
                .map(|(id, lot_code)| ReceivedLot { id, lot_code }),
            vendor_lot_id: r.vendor_lot_id,
            vendor_name: r.vendor_name,
            manufacturer: r.manufacturer,
            uom_code: r.uom_code,
            vendor_lot_code: r.vendor_lot_code,
            expiry: partial_date(r.expiry_date, r.expiry_date_precision.as_deref())?,
            qty: r.qty.normalize(),
            qc_result: r.qc_passed.map(|passed| {
                if passed {
                    FirstQcResult::Passed
                } else {
                    FirstQcResult::Failed
                }
            }),
        })
    }
}

#[derive(sqlx::FromRow)]
struct SignerRow {
    position: i16,
    name: String,
    updated_at: DateTime<Utc>,
    user_id: Option<Uuid>,
    username: Option<String>,
    email: Option<String>,
}

async fn fetch_signers(conn: &mut PgConnection) -> Result<ReportSigners, RepoError> {
    let rows: Vec<SignerRow> = sqlx::query_as(SELECT_SIGNERS)
        .bind(REPORT)
        .fetch_all(conn)
        .await
        .map_err(map_sqlx_error)?;
    let mut signers = ReportSigners::default();
    for row in rows {
        let index = usize::try_from(row.position - 1)
            .ok()
            .filter(|i| *i < SIGNER_COUNT)
            .ok_or_else(|| {
                RepoError::Unexpected(format!("vị trí ký lạ: {}", row.position).into())
            })?;
        signers.names[index] = row.name;
        if signers.updated_at.is_none_or(|t| t < row.updated_at) {
            signers.updated_at = Some(row.updated_at);
            signers.updated_by = user_ref(row.user_id, row.username, row.email);
        }
    }
    Ok(signers)
}

impl MaterialReceiptRepo for PgMaterialReceiptRepo {
    async fn rows(
        &self,
        month: PeriodMonth,
        limit: u32,
    ) -> Result<Vec<MaterialReceiptRow>, RepoError> {
        let rows: Vec<Row> = sqlx::query_as(SELECT_ROWS.as_str())
            .bind(month.first_day())
            .bind(month.next().first_day())
            .bind(i64::from(limit))
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(MaterialReceiptRow::try_from)
            .collect::<Result<_, _>>()?)
    }

    async fn signers(&self) -> Result<ReportSigners, RepoError> {
        let mut conn = self.pool.acquire().await.map_err(map_sqlx_error)?;
        fetch_signers(&mut conn).await
    }

    async fn save_signers(
        &self,
        names: &SignerNames,
        user_id: Option<Uuid>,
        actor: &str,
    ) -> Result<ReportSigners, RepoError> {
        let mut tx = begin_as(&self.pool, actor).await.map_err(map_sqlx_error)?;
        sqlx::query(SAVE_SIGNERS)
            .bind(REPORT)
            .bind(names.as_slice())
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        let signers = fetch_signers(&mut tx).await?;
        tx.commit().await.map_err(map_sqlx_error)?;
        Ok(signers)
    }
}
