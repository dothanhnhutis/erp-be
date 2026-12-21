use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        item::ItemRef,
        item_price::PriceUnit,
        production::{BASE_QTY_SCALE, BomRef, material_requirement},
        purchase_order::UserRef,
        vendor::VendorRef,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlanStatus {
    Draft,
    Confirmed,
    Cancelled,
}

impl PlanStatus {
    pub const ALL: [PlanStatus; 3] = [
        PlanStatus::Draft,
        PlanStatus::Confirmed,
        PlanStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PlanStatus::Draft => "DRAFT",
            PlanStatus::Confirmed => "CONFIRMED",
            PlanStatus::Cancelled => "CANCELLED",
        }
    }
}

impl std::str::FromStr for PlanStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        PlanStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidPlanStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlanAction {
    Buy,
    Make,
    NoBom,
}

impl PlanAction {
    pub const ALL: [PlanAction; 3] = [PlanAction::Buy, PlanAction::Make, PlanAction::NoBom];

    pub fn as_str(self) -> &'static str {
        match self {
            PlanAction::Buy => "BUY",
            PlanAction::Make => "MAKE",
            PlanAction::NoBom => "NO_BOM",
        }
    }
}

impl std::str::FromStr for PlanAction {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        PlanAction::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidPlanAction(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRecord {
    pub id: Uuid,
    pub plan_number: String,
    pub title: Option<String>,
    pub status: PlanStatus,
    pub revision: i32,
    pub include_incoming: bool,
    pub include_min_stock: bool,
    pub notes: Option<String>,
    pub first_date: Option<NaiveDate>,
    pub line_count: u64,
    pub purchase_order_count: u64,
    pub created_by: UserRef,
    pub confirmed_by: Option<UserRef>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanLineRecord {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub bom: BomRef,
    pub bom_effective_from: NaiveDate,
    pub bom_effective_to: Option<NaiveDate>,
    pub qty: Decimal,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty_base: Decimal,
    pub planned_date: NaiveDate,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPurchaseOrderRef {
    pub id: Uuid,
    pub po_number: String,
    pub status: String,
    pub vendor: VendorRef,
    pub line_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanDetail {
    pub plan: PlanRecord,
    pub lines: Vec<PlanLineRecord>,
    pub purchase_orders: Vec<PlanPurchaseOrderRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrpBomLine {
    pub item_id: Uuid,
    pub qty_base: Decimal,
    pub scrap_rate: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrpBom {
    pub id: Uuid,
    pub item_id: Uuid,
    pub output_qty_base: Decimal,
    pub yield_rate: Decimal,
    pub lines: Vec<MrpBomLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MrpStock {
    pub makeable: bool,
    pub counted_in_units: bool,
    pub available: Decimal,
    pub quarantine: Decimal,
    pub incoming: Decimal,
    pub min_stock: Option<Decimal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MrpOptions {
    pub include_incoming: bool,
    pub include_min_stock: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MrpDemand {
    pub bom_id: Uuid,
    pub qty_base: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrpNeed {
    pub item_id: Uuid,
    pub action: PlanAction,
    pub bom_id: Option<Uuid>,
    pub level: u32,
    pub required: Decimal,
    pub available: Decimal,
    pub quarantine: Decimal,
    pub incoming: Decimal,
    pub min_stock: Decimal,
    pub shortage: Decimal,
    pub suggested: Decimal,
}

pub struct MrpInput<'a> {
    pub demands: &'a [MrpDemand],
    pub boms: &'a HashMap<Uuid, MrpBom>,
    pub sub_boms: &'a HashMap<Uuid, Uuid>,
    pub stock: &'a HashMap<Uuid, MrpStock>,
    pub options: MrpOptions,
}

fn levels(input: &MrpInput<'_>) -> HashMap<Uuid, u32> {
    let mut level: HashMap<Uuid, u32> = HashMap::new();
    let mut stack: Vec<(Uuid, u32)> = input.demands.iter().map(|d| (d.bom_id, 0)).collect();
    while let Some((bom_id, depth)) = stack.pop() {
        let Some(bom) = input.boms.get(&bom_id) else {
            continue;
        };
        if depth > 64 {
            continue;
        }
        for line in &bom.lines {
            let next = depth + 1;
            let entry = level.entry(line.item_id).or_insert(0);
            if *entry >= next {
                continue;
            }
            *entry = next;
            if let Some(sub) = input.sub_boms.get(&line.item_id) {
                stack.push((*sub, next));
            }
        }
    }
    level
}

fn explode(
    bom: &MrpBom,
    qty_base: Decimal,
    stock: &HashMap<Uuid, MrpStock>,
    gross: &mut HashMap<Uuid, Decimal>,
) {
    for line in &bom.lines {
        let counted = stock.get(&line.item_id).is_some_and(|s| s.counted_in_units);
        let req = material_requirement(
            line.qty_base,
            bom.output_qty_base,
            qty_base,
            bom.yield_rate,
            line.scrap_rate,
            counted,
        );
        *gross.entry(line.item_id).or_default() += req.required_qty_base;
    }
}

fn round_up(qty: Decimal, counted: bool) -> Decimal {
    let scale = if counted { 0 } else { BASE_QTY_SCALE };
    qty.round_dp_with_strategy(scale, RoundingStrategy::AwayFromZero)
        .normalize()
}

fn positive(qty: Decimal) -> Decimal {
    qty.max(Decimal::ZERO)
}

pub fn plan_requirements(input: &MrpInput<'_>) -> Vec<MrpNeed> {
    let level = levels(input);
    let mut gross: HashMap<Uuid, Decimal> = HashMap::new();
    for d in input.demands {
        if let Some(bom) = input.boms.get(&d.bom_id) {
            explode(bom, d.qty_base, input.stock, &mut gross);
        }
    }
    let mut by_level: BTreeMap<u32, Vec<Uuid>> = BTreeMap::new();
    for (item, l) in &level {
        by_level.entry(*l).or_default().push(*item);
    }
    let mut needs = Vec::new();
    for (l, mut items) in by_level {
        items.sort();
        for item_id in items {
            let required = gross.get(&item_id).copied().unwrap_or_default();
            let s = input.stock.get(&item_id).copied().unwrap_or_default();
            let incoming = if input.options.include_incoming {
                s.incoming
            } else {
                Decimal::ZERO
            };
            let sub = input
                .sub_boms
                .get(&item_id)
                .and_then(|id| input.boms.get(id));
            let need = match sub {
                Some(bom) => {
                    let make = positive(required - s.available);
                    if make > Decimal::ZERO {
                        explode(bom, make, input.stock, &mut gross);
                    }
                    MrpNeed {
                        item_id,
                        action: PlanAction::Make,
                        bom_id: Some(bom.id),
                        level: l,
                        required: required.normalize(),
                        available: s.available.normalize(),
                        quarantine: s.quarantine.normalize(),
                        incoming: Decimal::ZERO,
                        min_stock: Decimal::ZERO,
                        shortage: make.normalize(),
                        suggested: make.normalize(),
                    }
                }
                None => {
                    let min_stock = if input.options.include_min_stock {
                        s.min_stock.unwrap_or_default()
                    } else {
                        Decimal::ZERO
                    };
                    let action = if s.makeable {
                        PlanAction::NoBom
                    } else {
                        PlanAction::Buy
                    };
                    MrpNeed {
                        item_id,
                        action,
                        bom_id: None,
                        level: l,
                        required: required.normalize(),
                        available: s.available.normalize(),
                        quarantine: s.quarantine.normalize(),
                        incoming: incoming.normalize(),
                        min_stock: min_stock.normalize(),
                        shortage: positive(required - s.available - incoming).normalize(),
                        suggested: round_up(
                            positive(required + min_stock - s.available - incoming),
                            s.counted_in_units,
                        ),
                    }
                }
            };
            needs.push(need);
        }
    }
    needs
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastPurchase {
    pub vendor: Option<VendorRef>,
    pub received_at: DateTime<Utc>,
    pub price_base_vnd: Decimal,
    pub vat_rate_pct: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanMaterial {
    pub item: ItemRef,
    pub is_semi_finished: bool,
    pub action: PlanAction,
    pub bom: Option<BomRef>,
    pub level: u32,
    pub unit: Option<PriceUnit>,
    pub required: Decimal,
    pub available: Decimal,
    pub quarantine: Decimal,
    pub incoming: Decimal,
    pub min_stock: Decimal,
    pub shortage: Decimal,
    pub suggested: Decimal,
    pub ordered: Decimal,
    pub last_purchase: Option<LastPurchase>,
    pub suggested_vendor: Option<VendorRef>,
    pub vendors: Vec<VendorRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRequirements {
    pub live: bool,
    pub computed_at: DateTime<Utc>,
    pub stock_date: Option<NaiveDate>,
    pub materials: Vec<PlanMaterial>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftPurchaseOrder {
    pub id: Uuid,
    pub po_number: String,
    pub vendor: VendorRef,
    pub currency: Currency,
    pub line_count: u64,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn dec(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn stock(available: &str) -> MrpStock {
        MrpStock {
            available: dec(available),
            ..Default::default()
        }
    }

    const ALL: MrpOptions = MrpOptions {
        include_incoming: true,
        include_min_stock: true,
    };

    fn need(needs: &[MrpNeed], item: Uuid) -> &MrpNeed {
        needs.iter().find(|n| n.item_id == item).unwrap()
    }

    #[test]
    fn statuses_and_actions_round_trip() {
        for s in PlanStatus::ALL {
            assert_eq!(PlanStatus::from_str(s.as_str()).unwrap(), s);
        }
        for a in PlanAction::ALL {
            assert_eq!(PlanAction::from_str(a.as_str()).unwrap(), a);
        }
        assert!(PlanStatus::from_str("X").is_err());
        assert!(PlanAction::from_str("X").is_err());
    }

    #[test]
    fn two_levels_use_semi_finished_stock_first() {
        let (fg, semi, oil, bottle) = (id(1), id(2), id(3), id(4));
        let (fg_bom, semi_bom) = (id(11), id(12));
        let boms = HashMap::from([
            (
                fg_bom,
                MrpBom {
                    id: fg_bom,
                    item_id: fg,
                    output_qty_base: dec("1"),
                    yield_rate: dec("1"),
                    lines: vec![
                        MrpBomLine {
                            item_id: semi,
                            qty_base: dec("50"),
                            scrap_rate: dec("0"),
                        },
                        MrpBomLine {
                            item_id: bottle,
                            qty_base: dec("1"),
                            scrap_rate: dec("0.02"),
                        },
                    ],
                },
            ),
            (
                semi_bom,
                MrpBom {
                    id: semi_bom,
                    item_id: semi,
                    output_qty_base: dec("1000"),
                    yield_rate: dec("0.8"),
                    lines: vec![MrpBomLine {
                        item_id: oil,
                        qty_base: dec("400"),
                        scrap_rate: dec("0"),
                    }],
                },
            ),
        ]);
        let sub_boms = HashMap::from([(semi, semi_bom)]);
        let stock = HashMap::from([
            (semi, stock("10000")),
            (
                oil,
                MrpStock {
                    available: dec("2000"),
                    quarantine: dec("500"),
                    incoming: dec("1000"),
                    min_stock: Some(dec("3000")),
                    ..Default::default()
                },
            ),
            (
                bottle,
                MrpStock {
                    counted_in_units: true,
                    available: dec("100"),
                    ..Default::default()
                },
            ),
        ]);
        let demands = [MrpDemand {
            bom_id: fg_bom,
            qty_base: dec("1000"),
        }];
        let input = MrpInput {
            demands: &demands,
            boms: &boms,
            sub_boms: &sub_boms,
            stock: &stock,
            options: ALL,
        };
        let needs = plan_requirements(&input);
        assert_eq!(needs.len(), 3);

        let s = need(&needs, semi);
        assert_eq!(s.action, PlanAction::Make);
        assert_eq!(s.bom_id, Some(semi_bom));
        assert_eq!(s.level, 1);
        assert_eq!(s.required, dec("50000"));
        assert_eq!(s.suggested, dec("40000"));

        let b = need(&needs, bottle);
        assert_eq!(b.action, PlanAction::Buy);
        assert_eq!(b.required, dec("1021"));
        assert_eq!(b.shortage, dec("921"));
        assert_eq!(b.suggested, dec("921"));

        let o = need(&needs, oil);
        assert_eq!(o.level, 2);
        assert_eq!(o.required, dec("20000"));
        assert_eq!(o.quarantine, dec("500"));
        assert_eq!(o.shortage, dec("17000"));
        assert_eq!(o.suggested, dec("20000"));

        let bare = plan_requirements(&MrpInput {
            options: MrpOptions {
                include_incoming: false,
                include_min_stock: false,
            },
            ..input
        });
        let o = need(&bare, oil);
        assert_eq!(o.incoming, dec("0"));
        assert_eq!(o.shortage, dec("18000"));
        assert_eq!(o.suggested, dec("18000"));
    }

    #[test]
    fn shared_components_are_summed_and_missing_boms_flagged() {
        let (a, b, semi, oil) = (id(1), id(2), id(3), id(4));
        let (a_bom, b_bom) = (id(11), id(12));
        let line = |item, qty: &str| MrpBomLine {
            item_id: item,
            qty_base: dec(qty),
            scrap_rate: dec("0"),
        };
        let boms = HashMap::from([
            (
                a_bom,
                MrpBom {
                    id: a_bom,
                    item_id: a,
                    output_qty_base: dec("10"),
                    yield_rate: dec("1"),
                    lines: vec![line(oil, "3"), line(semi, "1")],
                },
            ),
            (
                b_bom,
                MrpBom {
                    id: b_bom,
                    item_id: b,
                    output_qty_base: dec("10"),
                    yield_rate: dec("1"),
                    lines: vec![line(oil, "2")],
                },
            ),
        ]);
        let stock = HashMap::from([
            (oil, stock("5")),
            (
                semi,
                MrpStock {
                    makeable: true,
                    ..Default::default()
                },
            ),
        ]);
        let demands = [
            MrpDemand {
                bom_id: a_bom,
                qty_base: dec("20"),
            },
            MrpDemand {
                bom_id: b_bom,
                qty_base: dec("50"),
            },
        ];
        let sub_boms = HashMap::new();
        let needs = plan_requirements(&MrpInput {
            demands: &demands,
            boms: &boms,
            sub_boms: &sub_boms,
            stock: &stock,
            options: ALL,
        });
        let o = need(&needs, oil);
        assert_eq!(o.required, dec("16"));
        assert_eq!(o.shortage, dec("11"));
        let s = need(&needs, semi);
        assert_eq!(s.action, PlanAction::NoBom);
        assert_eq!(s.required, dec("2"));
        assert_eq!(s.suggested, dec("2"));
    }
}
