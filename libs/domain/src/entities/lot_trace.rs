use std::collections::HashSet;

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    customer::CustomerRef,
    item::ItemRef,
    production::ProductionOrderRecord,
    stock::{LotRecord, StockBinRef, StockDocRef},
    stock_issue::IssueType,
    vendor::VendorRef,
};

pub const TRACE_MAX_DEPTH: u32 = 10;
pub const TRACE_MAX_LOTS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TraceDirection {
    Backward,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceLimits {
    pub max_depth: u32,
    pub max_lots: usize,
}

impl Default for TraceLimits {
    fn default() -> Self {
        Self {
            max_depth: TRACE_MAX_DEPTH,
            max_lots: TRACE_MAX_LOTS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceLink {
    pub input_lot_id: Uuid,
    pub order_id: Uuid,
    pub output_lot_id: Option<Uuid>,
    pub qty_base: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracePoRef {
    pub id: Uuid,
    pub po_number: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptOrigin {
    pub vendor: Option<VendorRef>,
    pub seller_name: Option<String>,
    pub invoice_no: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub has_invoice_file: bool,
    pub purchase_order: Option<TracePoRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceDistribution {
    pub issue: StockDocRef,
    pub issue_type: IssueType,
    pub issued_at: DateTime<Utc>,
    pub vendor: Option<VendorRef>,
    pub customer: Option<CustomerRef>,
    pub counterparty: Option<String>,
    pub qty_base: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceBalance {
    pub bin: StockBinRef,
    pub qty_base: Decimal,
    pub reserved_qty_base: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceLot {
    pub lot: LotRecord,
    pub depth: u32,
    pub production_order_id: Option<Uuid>,
    pub receipt: Option<ReceiptOrigin>,
    pub distributions: Vec<TraceDistribution>,
    pub balances: Vec<TraceBalance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotTrace {
    pub direction: TraceDirection,
    pub lots: Vec<TraceLot>,
    pub orders: Vec<ProductionOrderRecord>,
    pub links: Vec<TraceLink>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketLotSummary {
    pub market_lot_code: String,
    pub item: ItemRef,
    pub batch_count: i64,
    pub produced_qty_base: Decimal,
    pub on_hand_qty_base: Decimal,
    pub sold_qty_base: Decimal,
    pub first_mfg_date: Option<NaiveDate>,
    pub last_mfg_date: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketLotDetail {
    pub summaries: Vec<MarketLotSummary>,
    pub trace: LotTrace,
}

#[derive(Debug, Clone)]
pub struct TraceWalk {
    direction: TraceDirection,
    limits: TraceLimits,
    level: u32,
    seen: HashSet<Uuid>,
    lots: Vec<(Uuid, u32)>,
    frontier: Vec<Uuid>,
    links: Vec<TraceLink>,
    truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceGraph {
    pub lots: Vec<(Uuid, u32)>,
    pub order_ids: Vec<Uuid>,
    pub links: Vec<TraceLink>,
    pub truncated: bool,
}

impl TraceWalk {
    pub fn new(root: Uuid, direction: TraceDirection, limits: TraceLimits) -> Self {
        Self::with_roots(vec![root], direction, limits)
    }

    pub fn with_roots(roots: Vec<Uuid>, direction: TraceDirection, limits: TraceLimits) -> Self {
        let mut seen = HashSet::new();
        let roots: Vec<Uuid> = roots.into_iter().filter(|id| seen.insert(*id)).collect();
        Self {
            direction,
            limits,
            level: 0,
            seen,
            lots: roots.iter().map(|id| (*id, 0)).collect(),
            frontier: roots,
            links: Vec::new(),
            truncated: false,
        }
    }

    pub fn frontier(&self) -> &[Uuid] {
        &self.frontier
    }

    pub fn absorb(&mut self, rows: Vec<TraceLink>) {
        let next_level = self.level + 1;
        if next_level > self.limits.max_depth {
            self.truncated |= !rows.is_empty();
            self.frontier.clear();
            return;
        }
        let mut next = Vec::new();
        for row in rows {
            let reached = match self.direction {
                TraceDirection::Backward => Some(row.input_lot_id),
                TraceDirection::Forward => row.output_lot_id,
            };
            if let Some(id) = reached
                && !self.seen.contains(&id)
            {
                if self.lots.len() >= self.limits.max_lots {
                    self.truncated = true;
                    continue;
                }
                self.seen.insert(id);
                self.lots.push((id, next_level));
                next.push(id);
            }
            self.links.push(row);
        }
        self.level = next_level;
        self.frontier = next;
    }

    pub fn finish(self) -> TraceGraph {
        let mut seen = HashSet::new();
        let order_ids = self
            .links
            .iter()
            .map(|l| l.order_id)
            .filter(|id| seen.insert(*id))
            .collect();
        TraceGraph {
            lots: self.lots,
            order_ids,
            links: self.links,
            truncated: self.truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn link(input: u128, order: u128, output: Option<u128>) -> TraceLink {
        TraceLink {
            input_lot_id: id(input),
            order_id: id(order),
            output_lot_id: output.map(id),
            qty_base: Decimal::ONE,
        }
    }

    fn run(
        root: u128,
        direction: TraceDirection,
        limits: TraceLimits,
        edges: &[TraceLink],
    ) -> TraceGraph {
        let mut walk = TraceWalk::new(id(root), direction, limits);
        while !walk.frontier().is_empty() {
            let frontier = walk.frontier().to_vec();
            let rows = edges
                .iter()
                .filter(|l| match direction {
                    TraceDirection::Forward => frontier.contains(&l.input_lot_id),
                    TraceDirection::Backward => {
                        l.output_lot_id.is_some_and(|o| frontier.contains(&o))
                    }
                })
                .cloned()
                .collect();
            walk.absorb(rows);
        }
        walk.finish()
    }

    fn chain() -> Vec<TraceLink> {
        vec![
            link(1, 100, Some(2)),
            link(5, 100, Some(2)),
            link(2, 101, Some(3)),
            link(2, 102, Some(4)),
            link(2, 103, None),
        ]
    }

    #[test]
    fn forward_reaches_every_output_and_open_order() {
        let g = run(1, TraceDirection::Forward, TraceLimits::default(), &chain());
        assert_eq!(g.lots, vec![(id(1), 0), (id(2), 1), (id(3), 2), (id(4), 2)]);
        assert_eq!(g.order_ids, vec![id(100), id(101), id(102), id(103)]);
        assert_eq!(g.links.len(), 4);
        assert!(!g.truncated);
    }

    #[test]
    fn backward_reaches_all_inputs() {
        let g = run(
            3,
            TraceDirection::Backward,
            TraceLimits::default(),
            &chain(),
        );
        assert_eq!(g.lots, vec![(id(3), 0), (id(2), 1), (id(1), 2), (id(5), 2)]);
        assert_eq!(g.order_ids, vec![id(101), id(100)]);
        assert!(!g.truncated);
    }

    #[test]
    fn lot_without_links_is_alone() {
        let g = run(9, TraceDirection::Forward, TraceLimits::default(), &chain());
        assert_eq!(g.lots, vec![(id(9), 0)]);
        assert!(g.links.is_empty() && g.order_ids.is_empty() && !g.truncated);
    }

    #[test]
    fn diamond_merges_lots() {
        let edges = vec![
            link(1, 10, Some(2)),
            link(1, 11, Some(3)),
            link(2, 12, Some(4)),
            link(3, 12, Some(4)),
        ];
        let g = run(1, TraceDirection::Forward, TraceLimits::default(), &edges);
        assert_eq!(g.lots, vec![(id(1), 0), (id(2), 1), (id(3), 1), (id(4), 2)]);
        assert_eq!(g.links.len(), 4);
        assert_eq!(g.order_ids, vec![id(10), id(11), id(12)]);
    }

    #[test]
    fn depth_limit_truncates() {
        let limits = TraceLimits {
            max_depth: 1,
            max_lots: 100,
        };
        let g = run(1, TraceDirection::Forward, limits, &chain());
        assert_eq!(g.lots, vec![(id(1), 0), (id(2), 1)]);
        assert_eq!(g.links.len(), 1);
        assert!(g.truncated);

        let limits = TraceLimits {
            max_depth: 2,
            max_lots: 100,
        };
        assert!(!run(1, TraceDirection::Forward, limits, &chain()).truncated);
    }

    #[test]
    fn lot_limit_drops_links_to_new_lots() {
        let limits = TraceLimits {
            max_depth: 10,
            max_lots: 3,
        };
        let g = run(1, TraceDirection::Forward, limits, &chain());
        assert_eq!(g.lots, vec![(id(1), 0), (id(2), 1), (id(3), 2)]);
        assert!(g.links.iter().all(|l| l.output_lot_id != Some(id(4))));
        assert!(g.order_ids.contains(&id(103)));
        assert!(g.truncated);
    }
}
