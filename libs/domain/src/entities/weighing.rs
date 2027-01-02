use rust_decimal::{Decimal, RoundingStrategy};
use uuid::Uuid;

use crate::entities::{
    item::ItemRef,
    production::ProductionOrderRecord,
    stock::StockDocStatus,
    stock_issue::{LINE_QTY_SCALE, StockIssueLineRecord},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeighingSlip {
    pub id: Uuid,
    pub issue_number: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeighingMaterial {
    pub id: Uuid,
    pub line_no: i32,
    pub phase_code: Option<String>,
    pub item: ItemRef,
    pub is_stock_tracked: bool,
    pub required_qty_base: Decimal,
    pub issued_qty_base: Decimal,
    pub weighed_qty_base: Decimal,
}

impl WeighingMaterial {
    pub fn taken_qty_base(&self) -> Decimal {
        self.issued_qty_base + self.weighed_qty_base
    }

    pub fn is_enough(&self) -> bool {
        self.taken_qty_base() >= self.required_qty_base
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeighingLine {
    pub issue_id: Uuid,
    pub issue_number: String,
    pub issue_status: StockDocStatus,
    pub line: StockIssueLineRecord,
    pub left_qty_base: Decimal,
}

impl WeighingLine {
    pub fn left_qty(&self) -> Decimal {
        if self.left_qty_base == self.line.qty_base {
            self.line.qty
        } else {
            (self.left_qty_base / self.line.conversion_factor)
                .round_dp_with_strategy(LINE_QTY_SCALE, RoundingStrategy::ToZero)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeighingView {
    pub order: ProductionOrderRecord,
    pub open_slip: Option<WeighingSlip>,
    pub materials: Vec<WeighingMaterial>,
    pub lines: Vec<WeighingLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeighingOutcome {
    pub view: WeighingView,
    pub line_id: Uuid,
    pub dropped_lines: u64,
}

pub fn convert_planned(planned: Decimal, from: Decimal, to: Decimal) -> Decimal {
    if from == to {
        return planned;
    }
    (planned * from / to)
        .round_dp(LINE_QTY_SCALE)
        .max(Decimal::new(1, LINE_QTY_SCALE))
}

pub fn share_left(net: &mut Decimal, line_qty: Decimal) -> Decimal {
    let share = line_qty.min((*net).max(Decimal::ZERO));
    *net -= share;
    share
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn planned_quantity_follows_the_weighing_unit() {
        assert_eq!(convert_planned(d("0.105"), d("1"), d("0.001")), d("105"));
        assert_eq!(convert_planned(d("105"), d("0.001"), d("1")), d("0.105"));
        assert_eq!(convert_planned(d("2.5"), d("1"), d("1")), d("2.5"));
        assert_eq!(convert_planned(d("0.2"), d("0.001"), d("1")), d("0.001"));
    }

    #[test]
    fn earlier_returns_reduce_what_is_left_line_by_line() {
        let mut net = d("7");
        assert_eq!(share_left(&mut net, d("5")), d("5"));
        assert_eq!(share_left(&mut net, d("5")), d("2"));
        assert_eq!(share_left(&mut net, d("5")), d("0"));
    }
}
