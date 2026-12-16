use std::collections::HashMap;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{
    customer::CustomerRecord, item::ItemRef, sales_order::SalesOrderRef, stock::StockDocRef,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallLot {
    pub id: Uuid,
    pub lot_code: String,
    pub item: ItemRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallDelivery {
    pub issue: StockDocRef,
    pub issued_at: DateTime<Utc>,
    pub lot_code: String,
    pub qty_base: Decimal,
    pub sales_order: Option<SalesOrderRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallShipment {
    pub customer_id: Option<Uuid>,
    pub counterparty: Option<String>,
    pub item: ItemRef,
    pub returned_qty_base: Decimal,
    pub delivery: RecallDelivery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallCustomer {
    pub customer: Option<CustomerRecord>,
    pub counterparty: Option<String>,
    pub item: ItemRef,
    pub issued_qty_base: Decimal,
    pub returned_qty_base: Decimal,
    pub deliveries: Vec<RecallDelivery>,
}

impl RecallCustomer {
    pub fn name(&self) -> Option<&str> {
        match &self.customer {
            Some(c) => Some(&c.name),
            None => self.counterparty.as_deref(),
        }
    }

    pub fn outstanding_qty_base(&self) -> Decimal {
        self.issued_qty_base - self.returned_qty_base
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotRecall {
    pub lots: Vec<RecallLot>,
    pub customers: Vec<RecallCustomer>,
    pub truncated: bool,
}

pub fn group_recall(
    shipments: Vec<RecallShipment>,
    mut customers: HashMap<Uuid, CustomerRecord>,
) -> Vec<RecallCustomer> {
    let mut index: HashMap<(Option<Uuid>, Option<String>, Uuid), usize> = HashMap::new();
    let mut groups: Vec<(Option<Uuid>, RecallCustomer)> = Vec::new();
    for s in shipments {
        let counterparty = match s.customer_id {
            Some(_) => None,
            None => s
                .counterparty
                .map(|c| c.trim().to_owned())
                .filter(|c| !c.is_empty()),
        };
        let key = (
            s.customer_id,
            counterparty.as_deref().map(str::to_lowercase),
            s.item.id,
        );
        let at = *index.entry(key).or_insert_with(|| {
            groups.push((
                s.customer_id,
                RecallCustomer {
                    customer: None,
                    counterparty,
                    item: s.item,
                    issued_qty_base: Decimal::ZERO,
                    returned_qty_base: Decimal::ZERO,
                    deliveries: Vec::new(),
                },
            ));
            groups.len() - 1
        });
        let group = &mut groups[at].1;
        group.issued_qty_base += s.delivery.qty_base;
        group.returned_qty_base += s.returned_qty_base;
        group.deliveries.push(s.delivery);
    }
    let mut uses: HashMap<Uuid, usize> = HashMap::new();
    for (id, _) in &groups {
        if let Some(id) = id {
            *uses.entry(*id).or_default() += 1;
        }
    }
    let mut out: Vec<RecallCustomer> = groups
        .into_iter()
        .map(|(id, mut group)| {
            group.customer = id.and_then(|id| {
                let left = uses.get_mut(&id)?;
                *left -= 1;
                match *left {
                    0 => customers.remove(&id),
                    _ => customers.get(&id).cloned(),
                }
            });
            group
        })
        .collect();
    out.sort_by(|a, b| {
        let key = |c: &RecallCustomer| {
            (
                c.outstanding_qty_base() <= Decimal::ZERO,
                c.name().is_none(),
                c.name().map(str::to_lowercase),
                c.item.code.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    out
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::entities::{item::ItemType, stock::StockDocKind};

    fn item(n: u128) -> ItemRef {
        ItemRef {
            id: Uuid::from_u128(n),
            code: format!("TP{n}"),
            name: format!("TP{n}"),
            item_type: ItemType::FinishedGood,
            base_uom_code: "PCS".into(),
            is_active: true,
        }
    }

    fn customer(n: u128, name: &str) -> CustomerRecord {
        let at = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        CustomerRecord {
            id: Uuid::from_u128(n),
            code: format!("KH{n}"),
            name: name.into(),
            alias: None,
            tax_code: None,
            address: None,
            phone: Some("0909".into()),
            email: None,
            contact_name: None,
            payment_term_days: None,
            notes: None,
            is_active: true,
            created_at: at,
            updated_at: at,
        }
    }

    fn ship(
        customer_id: Option<u128>,
        counterparty: Option<&str>,
        item_no: u128,
        qty: i64,
        returned: i64,
    ) -> RecallShipment {
        RecallShipment {
            customer_id: customer_id.map(Uuid::from_u128),
            counterparty: counterparty.map(Into::into),
            item: item(item_no),
            returned_qty_base: Decimal::from(returned),
            delivery: RecallDelivery {
                issue: StockDocRef {
                    kind: StockDocKind::Issue,
                    id: Uuid::now_v7(),
                    number: "GI".into(),
                    production_order_id: None,
                },
                issued_at: Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap(),
                lot_code: "L1".into(),
                qty_base: Decimal::from(qty),
                sales_order: None,
            },
        }
    }

    #[test]
    fn shipments_group_by_customer_and_item() {
        let customers = HashMap::from([
            (Uuid::from_u128(1), customer(1, "Bình")),
            (Uuid::from_u128(2), customer(2, "An")),
        ]);
        let groups = group_recall(
            vec![
                ship(Some(1), Some("chữ cũ"), 10, 5, 2),
                ship(Some(1), None, 10, 3, 0),
                ship(Some(1), None, 11, 1, 0),
                ship(Some(2), None, 10, 4, 4),
            ],
            customers,
        );
        let seen: Vec<_> = groups
            .iter()
            .map(|g| {
                (
                    g.name().unwrap(),
                    g.item.code.as_str(),
                    g.issued_qty_base,
                    g.outstanding_qty_base(),
                    g.deliveries.len(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("Bình", "TP10", Decimal::from(8), Decimal::from(6), 2),
                ("Bình", "TP11", Decimal::ONE, Decimal::ONE, 1),
                ("An", "TP10", Decimal::from(4), Decimal::ZERO, 1),
            ]
        );
        assert!(groups.iter().all(|g| g.customer.is_some()));
    }

    #[test]
    fn old_text_only_issues_group_by_name_and_nameless_ones_come_last() {
        let groups = group_recall(
            vec![
                ship(None, None, 10, 1, 0),
                ship(None, Some("Đại lý A"), 10, 2, 0),
                ship(None, Some(" đại lý a "), 10, 3, 0),
                ship(None, Some("  "), 10, 4, 0),
            ],
            HashMap::new(),
        );
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name(), Some("Đại lý A"));
        assert_eq!(groups[0].issued_qty_base, Decimal::from(5));
        assert_eq!(groups[1].name(), None);
        assert_eq!(groups[1].issued_qty_base, Decimal::from(5));
        assert!(groups.iter().all(|g| g.customer.is_none()));
    }
}
