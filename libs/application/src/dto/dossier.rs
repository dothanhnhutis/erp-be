use chrono::NaiveDate;
use domain::entities::{
    dossier::{
        Dossier, DossierBatch, DossierFile, DossierGap, DossierInvoice, DossierInvoiceSource,
        DossierMaterial, DossierReceipt, DossierReevaluation, DossierVendorLot,
    },
    production::{ProductionOrderRecord, ProductionOrderStatus, ProductionType},
};
use rust_decimal::Decimal;
use serde::Serialize;
use uuid::Uuid;

use crate::dto::purchasing::ItemRefResponse;

#[derive(Debug, Serialize)]
pub struct DossierOrderResponse {
    pub id: Uuid,
    pub order_number: String,
    pub batch_no: String,
    pub production_type: ProductionType,
    pub status: ProductionOrderStatus,
    pub item: ItemRefResponse,
    pub market_lot_code: Option<String>,
    pub used_expired_lots: Vec<String>,
}

impl From<ProductionOrderRecord> for DossierOrderResponse {
    fn from(o: ProductionOrderRecord) -> Self {
        Self {
            id: o.id,
            order_number: o.order_number,
            batch_no: o.batch_no,
            production_type: o.production_type,
            status: o.status,
            item: o.item.into(),
            market_lot_code: o.market_lot_code,
            used_expired_lots: o.used_expired_lots,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DossierFileResponse {
    pub original_name: String,
    pub size_bytes: u64,
}

impl From<DossierFile> for DossierFileResponse {
    fn from(f: DossierFile) -> Self {
        Self {
            original_name: f.original_name,
            size_bytes: f.size_bytes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DossierInvoiceResponse {
    pub source: DossierInvoiceSource,
    pub id: Uuid,
    pub number: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub files: Vec<DossierFileResponse>,
}

impl From<DossierInvoice> for DossierInvoiceResponse {
    fn from(i: DossierInvoice) -> Self {
        Self {
            source: i.source,
            id: i.id,
            number: i.number,
            invoice_date: i.invoice_date,
            files: i.files.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DossierReevaluationResponse {
    pub tested_on: NaiveDate,
    pub new_expiry_date: Option<NaiveDate>,
    pub original_name: String,
    pub size_bytes: u64,
}

impl From<DossierReevaluation> for DossierReevaluationResponse {
    fn from(r: DossierReevaluation) -> Self {
        Self {
            tested_on: r.tested_on,
            new_expiry_date: r.new_expiry_date,
            original_name: r.file.original_name,
            size_bytes: r.file.size_bytes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DossierLotResponse {
    pub id: Uuid,
    pub lot_code: String,
}

#[derive(Debug, Serialize)]
pub struct DossierVendorLotResponse {
    pub id: Uuid,
    pub vendor_lot_code: String,
}

impl From<DossierVendorLot> for DossierVendorLotResponse {
    fn from(l: DossierVendorLot) -> Self {
        Self {
            id: l.id,
            vendor_lot_code: l.vendor_lot_code,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DossierReceiptResponse {
    pub id: Uuid,
    pub gr_number: String,
}

impl From<DossierReceipt> for DossierReceiptResponse {
    fn from(r: DossierReceipt) -> Self {
        Self {
            id: r.id,
            gr_number: r.gr_number,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DossierMaterialResponse {
    pub item: ItemRefResponse,
    pub lot: DossierLotResponse,
    pub vendor_lot: Option<DossierVendorLotResponse>,
    pub vendor_name: Option<String>,
    pub receipt: Option<DossierReceiptResponse>,
    pub qty_base: Decimal,
    pub base_uom_code: String,
    pub produced_by_order_id: Option<Uuid>,
    pub coa: Option<DossierFileResponse>,
    pub reevaluations: Vec<DossierReevaluationResponse>,
    pub invoices: Vec<DossierInvoiceResponse>,
    pub missing: Vec<DossierGap>,
}

impl From<DossierMaterial> for DossierMaterialResponse {
    fn from(m: DossierMaterial) -> Self {
        let missing = m.missing();
        Self {
            base_uom_code: m.item.base_uom_code.clone(),
            item: m.item.into(),
            lot: DossierLotResponse {
                id: m.lot_id,
                lot_code: m.lot_code,
            },
            vendor_lot: m.vendor_lot.map(Into::into),
            vendor_name: m.vendor_name,
            receipt: m.receipt.map(Into::into),
            qty_base: m.qty_base,
            produced_by_order_id: m.produced_by_order_id,
            coa: m.coa.map(Into::into),
            reevaluations: m.reevaluations.into_iter().map(Into::into).collect(),
            invoices: m
                .invoices
                .into_iter()
                .filter(|i| !i.files.is_empty())
                .map(Into::into)
                .collect(),
            missing,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DossierBatchResponse {
    pub order: DossierOrderResponse,
    pub materials: Vec<DossierMaterialResponse>,
}

impl From<DossierBatch> for DossierBatchResponse {
    fn from(b: DossierBatch) -> Self {
        Self {
            order: b.order.into(),
            materials: b.materials.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DossierResponse {
    pub order: DossierOrderResponse,
    pub batches: Vec<DossierBatchResponse>,
    pub file_count: usize,
    pub total_bytes: u64,
    pub missing_count: usize,
}

impl DossierResponse {
    pub fn new(
        order: ProductionOrderRecord,
        dossier: Dossier,
        file_count: usize,
        total_bytes: u64,
    ) -> Self {
        let batches: Vec<DossierBatchResponse> =
            dossier.batches.into_iter().map(Into::into).collect();
        let missing_count = batches
            .iter()
            .flat_map(|b| &b.materials)
            .map(|m| m.missing.len())
            .sum();
        Self {
            order: order.into(),
            batches,
            file_count,
            total_bytes,
            missing_count,
        }
    }
}
