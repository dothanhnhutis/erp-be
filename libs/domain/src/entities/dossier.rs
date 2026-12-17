use std::collections::HashSet;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use uuid::Uuid;

use super::{
    item::{ItemRef, ItemType},
    production::ProductionOrderRecord,
};

pub const DOSSIER_MAX_DEPTH: u32 = 10;
pub const DOSSIER_MAX_ORDERS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DossierLimits {
    pub max_depth: u32,
    pub max_orders: usize,
}

impl Default for DossierLimits {
    fn default() -> Self {
        Self {
            max_depth: DOSSIER_MAX_DEPTH,
            max_orders: DOSSIER_MAX_ORDERS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DossierFile {
    pub id: Uuid,
    pub key: String,
    pub original_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DossierInvoiceSource {
    VendorInvoice,
    GoodsReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DossierInvoice {
    pub source: DossierInvoiceSource,
    pub id: Uuid,
    pub number: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub files: Vec<DossierFile>,
}

impl DossierInvoice {
    fn same_number(&self, other: &Self) -> bool {
        match (&self.number, &other.number) {
            (Some(a), Some(b)) => comparable_number(a) == comparable_number(b),
            _ => false,
        }
    }
}

fn comparable_number(number: &str) -> String {
    let compact: String = number
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_uppercase)
        .collect();
    match compact.trim_start_matches('0') {
        "" => compact,
        trimmed => trimmed.to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DossierGap {
    Coa,
    Invoice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DossierVendorLot {
    pub id: Uuid,
    pub vendor_lot_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DossierReceipt {
    pub id: Uuid,
    pub gr_number: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DossierReevaluation {
    pub tested_on: NaiveDate,
    pub new_expiry_date: Option<NaiveDate>,
    pub file: DossierFile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DossierMaterial {
    pub item: ItemRef,
    pub lot_id: Uuid,
    pub lot_code: String,
    pub vendor_lot: Option<DossierVendorLot>,
    pub vendor_name: Option<String>,
    pub receipt: Option<DossierReceipt>,
    pub qty_base: Decimal,
    pub produced_by_order_id: Option<Uuid>,
    pub coa: Option<DossierFile>,
    pub reevaluations: Vec<DossierReevaluation>,
    pub invoices: Vec<DossierInvoice>,
}

impl DossierMaterial {
    pub fn missing(&self) -> Vec<DossierGap> {
        if self.produced_by_order_id.is_some() {
            return Vec::new();
        }
        let mut gaps = Vec::new();
        if self.coa.is_none()
            && matches!(
                self.item.item_type,
                ItemType::RawMaterial | ItemType::Solvent
            )
        {
            gaps.push(DossierGap::Coa);
        }
        if !self.invoices_complete() {
            gaps.push(DossierGap::Invoice);
        }
        gaps
    }

    fn invoices_complete(&self) -> bool {
        let filed: Vec<&DossierInvoice> = self
            .invoices
            .iter()
            .filter(|i| !i.files.is_empty())
            .collect();
        !filed.is_empty()
            && self
                .invoices
                .iter()
                .filter(|i| i.files.is_empty())
                .all(|i| filed.iter().any(|f| f.same_number(i)))
    }
}

pub fn merge_invoices(
    mut vendor: Vec<DossierInvoice>,
    receipt: Option<DossierInvoice>,
) -> Vec<DossierInvoice> {
    if let Some(receipt) = receipt {
        let covered = vendor
            .iter()
            .any(|v| !v.files.is_empty() && v.same_number(&receipt));
        if !covered && !receipt.files.is_empty() {
            vendor.push(receipt);
        }
    }
    vendor
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DossierBatch {
    pub order: ProductionOrderRecord,
    pub materials: Vec<DossierMaterial>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dossier {
    pub batches: Vec<DossierBatch>,
    pub truncated: bool,
}

pub struct DossierWalk {
    limits: DossierLimits,
    level: u32,
    seen: HashSet<Uuid>,
    orders: Vec<(Uuid, u32)>,
    frontier: Vec<Uuid>,
    truncated: bool,
}

impl DossierWalk {
    pub fn new(root: Uuid, limits: DossierLimits) -> Self {
        Self {
            limits,
            level: 0,
            seen: HashSet::from([root]),
            orders: vec![(root, 0)],
            frontier: vec![root],
            truncated: false,
        }
    }

    pub fn frontier(&self) -> &[Uuid] {
        &self.frontier
    }

    pub fn advance(&mut self, inputs: impl IntoIterator<Item = Uuid>) {
        self.level += 1;
        let mut next = Vec::new();
        for id in inputs {
            if self.seen.contains(&id) {
                continue;
            }
            if self.level > self.limits.max_depth || self.orders.len() >= self.limits.max_orders {
                self.truncated = true;
                break;
            }
            self.seen.insert(id);
            self.orders.push((id, self.level));
            next.push(id);
        }
        self.frontier = next;
    }

    pub fn finish(self) -> (Vec<(Uuid, u32)>, bool) {
        (self.orders, self.truncated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn file(n: u128) -> DossierFile {
        DossierFile {
            id: id(n),
            key: format!("k/{n}"),
            original_name: format!("{n}.pdf"),
            mime_type: "application/pdf".into(),
            size_bytes: 10,
        }
    }

    fn invoice(
        source: DossierInvoiceSource,
        number: Option<&str>,
        files: Vec<DossierFile>,
    ) -> DossierInvoice {
        DossierInvoice {
            source,
            id: id(900),
            number: number.map(str::to_owned),
            invoice_date: None,
            files,
        }
    }

    fn vendor(number: &str, files: Vec<DossierFile>) -> DossierInvoice {
        invoice(DossierInvoiceSource::VendorInvoice, Some(number), files)
    }

    fn receipt(number: Option<&str>, files: Vec<DossierFile>) -> Option<DossierInvoice> {
        Some(invoice(DossierInvoiceSource::GoodsReceipt, number, files))
    }

    fn material(t: ItemType, invoices: Vec<DossierInvoice>) -> DossierMaterial {
        DossierMaterial {
            item: ItemRef {
                id: id(1),
                code: "A".into(),
                name: "A".into(),
                item_type: t,
                base_uom_code: "KG".into(),
                is_active: true,
            },
            lot_id: id(2),
            lot_code: "L1".into(),
            vendor_lot: None,
            vendor_name: None,
            receipt: None,
            qty_base: Decimal::ONE,
            produced_by_order_id: None,
            coa: None,
            reevaluations: Vec::new(),
            invoices,
        }
    }

    #[test]
    fn same_invoice_number_keeps_the_vendor_invoice_when_it_has_a_file() {
        let kept = merge_invoices(
            vec![vendor("0000123", vec![file(1)])],
            receipt(Some("123"), vec![file(2)]),
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].source, DossierInvoiceSource::VendorInvoice);

        let both = merge_invoices(
            vec![vendor("123", vec![])],
            receipt(Some("123"), vec![file(2)]),
        );
        assert_eq!(both.len(), 2);
        assert!(
            material(ItemType::Packaging, both).missing().is_empty(),
            "file ở phiếu nhập bù cho hoá đơn cùng số"
        );

        let other = merge_invoices(
            vec![vendor("123", vec![file(1)])],
            receipt(Some("124"), vec![file(2)]),
        );
        assert_eq!(other.len(), 2);
        let unnumbered = merge_invoices(
            vec![vendor("0", vec![file(1)])],
            receipt(None, vec![file(2)]),
        );
        assert_eq!(unnumbered.len(), 2);
        assert!(merge_invoices(vec![], receipt(Some("1"), vec![])).is_empty());
    }

    #[test]
    fn gaps_depend_on_item_type_and_origin() {
        use DossierGap::*;
        assert_eq!(
            material(ItemType::RawMaterial, vec![]).missing(),
            [Coa, Invoice]
        );
        assert_eq!(
            material(ItemType::Solvent, vec![]).missing(),
            [Coa, Invoice]
        );
        assert_eq!(material(ItemType::Packaging, vec![]).missing(), [Invoice]);

        let mut full = material(ItemType::RawMaterial, vec![vendor("1", vec![file(1)])]);
        full.coa = Some(file(3));
        assert!(full.missing().is_empty());
        full.invoices.push(vendor("2", vec![]));
        assert_eq!(full.missing(), [Invoice]);

        let mut produced = material(ItemType::SemiFinished, vec![]);
        produced.produced_by_order_id = Some(id(5));
        assert!(produced.missing().is_empty());
    }

    #[test]
    fn walk_visits_each_order_once_and_stops_on_loops() {
        let mut walk = DossierWalk::new(id(1), DossierLimits::default());
        walk.advance([id(2), id(3), id(2)]);
        assert_eq!(walk.frontier(), [id(2), id(3)]);
        walk.advance([id(1), id(3)]);
        assert!(walk.frontier().is_empty());
        assert_eq!(
            walk.finish(),
            (vec![(id(1), 0), (id(2), 1), (id(3), 1)], false)
        );
    }

    #[test]
    fn walk_reports_truncation() {
        let mut deep = DossierWalk::new(
            id(1),
            DossierLimits {
                max_depth: 1,
                max_orders: 10,
            },
        );
        deep.advance([id(2)]);
        deep.advance([id(1)]);
        assert!(!deep.truncated);
        let mut deep = DossierWalk::new(
            id(1),
            DossierLimits {
                max_depth: 1,
                max_orders: 10,
            },
        );
        deep.advance([id(2)]);
        deep.advance([id(3)]);
        assert!(deep.frontier().is_empty() && deep.finish().1);

        let mut wide = DossierWalk::new(
            id(1),
            DossierLimits {
                max_depth: 5,
                max_orders: 2,
            },
        );
        wide.advance([id(2), id(3)]);
        assert_eq!(wide.finish(), (vec![(id(1), 0), (id(2), 1)], true));
    }
}
