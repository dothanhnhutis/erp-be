use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use domain::{
    entities::dossier::{
        Dossier, DossierBatch, DossierFile, DossierInvoice, DossierInvoiceSource, DossierLimits,
        DossierMaterial, DossierReceipt, DossierReevaluation, DossierVendorLot, DossierWalk,
        merge_invoices,
    },
    repositories::{RepoError, dossier::DossierRepo},
};
use rust_decimal::Decimal;
use sqlx::{
    PgConnection, PgPool,
    types::{chrono::NaiveDate, uuid::Uuid},
};

use super::order::fetch_records;
use crate::{
    persistence::error::map_sqlx_error,
    repositories::stock::{
        ITEM_COLUMNS, ItemCols,
        trace::{CONSUMED_BY_ORDERS, begin_read_only},
    },
};

static INPUTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        r#"
    WITH o AS (SELECT unnest($1::UUID[]) AS order_id),
    {CONSUMED_BY_ORDERS}
    SELECT c.order_id, c.lot_id, l.production_order_id AS produced_by_order_id,
           -sum(c.qty_base) AS qty_base
    FROM c JOIN lots l ON l.id = c.lot_id
    GROUP BY c.order_id, c.lot_id, l.production_order_id
    HAVING sum(c.qty_base) < 0
    ORDER BY c.order_id, c.lot_id
"#
    )
});

static LOTS: LazyLock<String> = LazyLock::new(|| {
    format!(
        r#"
    SELECT l.id AS lot_id, l.lot_code, vl.id AS vendor_lot_id, vl.vendor_lot_code, vl.coa_file_id,
           COALESCE(NULLIF(btrim(gv.alias), ''), gv.name, gr.seller_name,
                    NULLIF(btrim(lv.alias), ''), lv.name) AS vendor_name,
           gr.id AS receipt_id, gr.gr_number, gr.invoice_no, gr.invoice_date, gr.invoice_file_id,
           {ITEM_COLUMNS}
    FROM lots l
    JOIN items i ON i.id = l.item_id
    JOIN uoms bu ON bu.id = i.base_uom_id
    LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id
    LEFT JOIN vendors lv ON lv.id = vl.vendor_id
    LEFT JOIN (goods_receipt_lines grl
               JOIN goods_receipts gr ON gr.id = grl.gr_id AND gr.status <> 'CANCELLED')
           ON grl.lot_id = l.id
    LEFT JOIN vendors gv ON gv.id = gr.vendor_id
    WHERE l.id = ANY($1)
    ORDER BY i.code, l.lot_code
"#
    )
});

const VENDOR_INVOICES: &str = r#"
    SELECT DISTINCT grl.lot_id, vi.id, vi.number, vi.invoice_date, vi.file_id, vi.xml_file_id
    FROM goods_receipt_lines grl
    JOIN vendor_invoice_lines vil ON vil.gr_line_id = grl.id
    JOIN vendor_invoices vi ON vi.id = vil.invoice_id AND vi.status <> 'CANCELLED'
    WHERE grl.lot_id = ANY($1)
    ORDER BY grl.lot_id, vi.invoice_date, vi.number, vi.id
"#;

const REEVALUATIONS: &str = r#"
    SELECT lot_id, tested_on, new_expiry_date, file_id
    FROM lot_reevaluations
    WHERE lot_id = ANY($1) AND result = 'PASS'
    ORDER BY lot_id, created_at, id
"#;

const FILES: &str = "SELECT id, path, original_name, mime_type, size FROM files \
     WHERE id = ANY($1) AND deleted_at IS NULL";

#[derive(sqlx::FromRow)]
struct InputRow {
    order_id: Uuid,
    lot_id: Uuid,
    produced_by_order_id: Option<Uuid>,
    qty_base: Decimal,
}

#[derive(sqlx::FromRow)]
struct LotRow {
    lot_id: Uuid,
    lot_code: String,
    vendor_lot_id: Option<Uuid>,
    vendor_lot_code: Option<String>,
    coa_file_id: Option<Uuid>,
    vendor_name: Option<String>,
    receipt_id: Option<Uuid>,
    gr_number: Option<String>,
    invoice_no: Option<String>,
    invoice_date: Option<NaiveDate>,
    invoice_file_id: Option<Uuid>,
    #[sqlx(flatten)]
    item: ItemCols,
}

#[derive(sqlx::FromRow)]
struct InvoiceRow {
    lot_id: Uuid,
    id: Uuid,
    number: String,
    invoice_date: NaiveDate,
    file_id: Option<Uuid>,
    xml_file_id: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct ReevaluationRow {
    lot_id: Uuid,
    tested_on: NaiveDate,
    new_expiry_date: Option<NaiveDate>,
    file_id: Uuid,
}

#[derive(sqlx::FromRow)]
struct FileRow {
    id: Uuid,
    path: String,
    original_name: String,
    mime_type: String,
    size: i64,
}

impl From<FileRow> for DossierFile {
    fn from(r: FileRow) -> Self {
        Self {
            id: r.id,
            key: r.path,
            original_name: r.original_name,
            mime_type: r.mime_type,
            size_bytes: r.size.max(0).unsigned_abs(),
        }
    }
}

#[derive(Clone)]
pub struct PgDossierRepo {
    pool: PgPool,
    limits: DossierLimits,
}

impl PgDossierRepo {
    pub fn new(pool: PgPool) -> Self {
        Self::with_limits(pool, DossierLimits::default())
    }

    pub fn with_limits(pool: PgPool, limits: DossierLimits) -> Self {
        Self { pool, limits }
    }
}

async fn fetch_files(
    conn: &mut PgConnection,
    ids: Vec<Uuid>,
) -> Result<HashMap<Uuid, DossierFile>, RepoError> {
    let rows: Vec<FileRow> = sqlx::query_as(FILES)
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(rows.into_iter().map(|r| (r.id, r.into())).collect())
}

async fn fetch_lots(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<DossierMaterial>, RepoError> {
    let lots: Vec<LotRow> = sqlx::query_as(LOTS.as_str())
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    let invoices: Vec<InvoiceRow> = sqlx::query_as(VENDOR_INVOICES)
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;

    let reevaluations: Vec<ReevaluationRow> = sqlx::query_as(REEVALUATIONS)
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;

    let file_ids: HashSet<Uuid> = lots
        .iter()
        .flat_map(|l| [l.coa_file_id, l.invoice_file_id])
        .chain(invoices.iter().flat_map(|i| [i.file_id, i.xml_file_id]))
        .chain(reevaluations.iter().map(|r| Some(r.file_id)))
        .flatten()
        .collect();
    let files = fetch_files(conn, file_ids.into_iter().collect()).await?;
    let pick = |ids: &[Option<Uuid>]| -> Vec<DossierFile> {
        ids.iter()
            .flatten()
            .filter_map(|id| files.get(id).cloned())
            .collect()
    };

    let mut by_lot: HashMap<Uuid, Vec<DossierInvoice>> = HashMap::new();
    for i in invoices {
        by_lot.entry(i.lot_id).or_default().push(DossierInvoice {
            source: DossierInvoiceSource::VendorInvoice,
            id: i.id,
            number: Some(i.number),
            invoice_date: Some(i.invoice_date),
            files: pick(&[i.file_id, i.xml_file_id]),
        });
    }

    let mut tests: HashMap<Uuid, Vec<DossierReevaluation>> = HashMap::new();
    for r in reevaluations {
        if let Some(file) = files.get(&r.file_id) {
            tests
                .entry(r.lot_id)
                .or_default()
                .push(DossierReevaluation {
                    tested_on: r.tested_on,
                    new_expiry_date: r.new_expiry_date,
                    file: file.clone(),
                });
        }
    }

    lots.into_iter()
        .map(|l| {
            let receipt = match (l.receipt_id, l.gr_number) {
                (Some(id), Some(gr_number)) => Some(DossierReceipt { id, gr_number }),
                _ => None,
            };
            let receipt_invoice = l.receipt_id.map(|id| DossierInvoice {
                source: DossierInvoiceSource::GoodsReceipt,
                id,
                number: l.invoice_no,
                invoice_date: l.invoice_date,
                files: pick(&[l.invoice_file_id]),
            });
            let vendor_lot = match (l.vendor_lot_id, l.vendor_lot_code) {
                (Some(id), Some(vendor_lot_code)) => Some(DossierVendorLot {
                    id,
                    vendor_lot_code,
                }),
                _ => None,
            };
            Ok(DossierMaterial {
                item: l.item.try_into()?,
                lot_id: l.lot_id,
                lot_code: l.lot_code,
                vendor_lot,
                vendor_name: l.vendor_name,
                receipt,
                qty_base: Decimal::ZERO,
                produced_by_order_id: None,
                coa: pick(&[l.coa_file_id]).pop(),
                reevaluations: tests.remove(&l.lot_id).unwrap_or_default(),
                invoices: merge_invoices(
                    by_lot.remove(&l.lot_id).unwrap_or_default(),
                    receipt_invoice,
                ),
            })
        })
        .collect()
}

impl DossierRepo for PgDossierRepo {
    async fn find(&self, order_id: Uuid) -> Result<Option<Dossier>, RepoError> {
        let mut tx = begin_read_only(&self.pool).await?;
        if fetch_records(&mut tx, &[order_id]).await?.is_empty() {
            return Ok(None);
        }

        let mut walk = DossierWalk::new(order_id, self.limits);
        let mut inputs: Vec<InputRow> = Vec::new();
        while !walk.frontier().is_empty() {
            let rows: Vec<InputRow> = sqlx::query_as(INPUTS.as_str())
                .bind(walk.frontier())
                .fetch_all(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
            walk.advance(rows.iter().filter_map(|r| r.produced_by_order_id));
            inputs.extend(rows);
        }
        let (visited, truncated) = walk.finish();

        let depths: HashMap<Uuid, u32> = visited.into_iter().collect();
        let order_ids: Vec<Uuid> = depths.keys().copied().collect();
        let mut orders = fetch_records(&mut tx, &order_ids).await?;
        orders.sort_by(|a, b| {
            (depths[&a.id], &a.order_number).cmp(&(depths[&b.id], &b.order_number))
        });

        let lot_ids: Vec<Uuid> = inputs
            .iter()
            .map(|r| r.lot_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let lots = fetch_lots(&mut tx, &lot_ids).await?;
        tx.commit().await.map_err(map_sqlx_error)?;

        let mut used: HashMap<Uuid, HashMap<Uuid, InputRow>> = HashMap::new();
        for row in inputs {
            used.entry(row.order_id)
                .or_default()
                .insert(row.lot_id, row);
        }
        let batches = orders
            .into_iter()
            .map(|order| {
                let used = used.remove(&order.id).unwrap_or_default();
                let materials = lots
                    .iter()
                    .filter_map(|lot| {
                        let row = used.get(&lot.lot_id)?;
                        Some(DossierMaterial {
                            qty_base: row.qty_base.normalize(),
                            produced_by_order_id: row.produced_by_order_id,
                            ..lot.clone()
                        })
                    })
                    .collect();
                DossierBatch { order, materials }
            })
            .collect();
        Ok(Some(Dossier { batches, truncated }))
    }
}
