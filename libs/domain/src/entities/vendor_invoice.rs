use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        document_event::DocumentEventRecord,
        einvoice::InvoiceXmlCheck,
        goods_receipt::allocate_extra_cost,
        item::ItemRef,
        payable::InvoiceSettlement,
        purchase_order::UserRef,
        stock::{CoaFile, StockDocStatus},
        vendor::VendorRef,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum InvoiceStatus {
    Draft,
    PendingApproval,
    Posted,
    Cancelled,
}

impl InvoiceStatus {
    pub const ALL: [InvoiceStatus; 4] = [
        InvoiceStatus::Draft,
        InvoiceStatus::PendingApproval,
        InvoiceStatus::Posted,
        InvoiceStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            InvoiceStatus::Draft => "DRAFT",
            InvoiceStatus::PendingApproval => "PENDING_APPROVAL",
            InvoiceStatus::Posted => "POSTED",
            InvoiceStatus::Cancelled => "CANCELLED",
        }
    }

    pub fn holds_quantity(self) -> bool {
        matches!(self, InvoiceStatus::PendingApproval | InvoiceStatus::Posted)
    }
}

impl std::str::FromStr for InvoiceStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        InvoiceStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidInvoiceStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MatchStatus {
    Matched,
    Variance,
}

impl MatchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MatchStatus::Matched => "MATCHED",
            MatchStatus::Variance => "VARIANCE",
        }
    }
}

impl std::str::FromStr for MatchStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "MATCHED" => Ok(MatchStatus::Matched),
            "VARIANCE" => Ok(MatchStatus::Variance),
            other => Err(DomainError::InvalidMatchStatus(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum InvoiceLineType {
    Goods,
    Freight,
    Other,
}

impl InvoiceLineType {
    pub const ALL: [InvoiceLineType; 3] = [
        InvoiceLineType::Goods,
        InvoiceLineType::Freight,
        InvoiceLineType::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            InvoiceLineType::Goods => "GOODS",
            InvoiceLineType::Freight => "FREIGHT",
            InvoiceLineType::Other => "OTHER",
        }
    }
}

impl std::str::FromStr for InvoiceLineType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        InvoiceLineType::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidInvoiceLineType(s.to_owned()))
    }
}

pub fn price_exceeds(agreed: Decimal, invoice_price: Decimal, tolerance_pct: Decimal) -> bool {
    if agreed.is_zero() {
        return invoice_price > Decimal::ZERO;
    }
    (invoice_price - agreed).abs() * Decimal::ONE_HUNDRED > tolerance_pct * agreed
}

pub fn price_diff_pct(agreed: Decimal, invoice_price: Decimal) -> Option<Decimal> {
    (!agreed.is_zero())
        .then(|| ((invoice_price - agreed) * Decimal::ONE_HUNDRED / agreed).round_dp(2))
}

pub fn qty_exceeds(ordered_base: Decimal, invoiced_base: Decimal, tolerance_pct: Decimal) -> bool {
    invoiced_base * Decimal::ONE_HUNDRED > ordered_base * (Decimal::ONE_HUNDRED + tolerance_pct)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CostLine {
    pub qty: Decimal,
    pub qty_base: Decimal,
    pub invoice_price: Decimal,
    pub line_amount: Decimal,
    pub gr_price: Decimal,
    pub gr_rate: Decimal,
}

pub fn cost_deltas(lines: &[CostLine], invoice_rate: Decimal, freight: Decimal) -> Vec<Decimal> {
    let freight_parts = allocate_extra_cost(
        freight,
        &lines
            .iter()
            .map(|l| (l.line_amount, l.qty_base))
            .collect::<Vec<_>>(),
    );
    lines
        .iter()
        .zip(freight_parts)
        .map(|(l, part)| {
            let invoiced = l.qty * l.invoice_price * invoice_rate;
            let received = l.qty * l.gr_price * l.gr_rate;
            (invoiced - received).round_dp(2) + (part * invoice_rate).round_dp(2)
        })
        .collect()
}

pub fn unit_cost_delta(amount_vnd: Decimal, lot_qty_base: Decimal) -> Decimal {
    if lot_qty_base <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    (amount_vnd / lot_qty_base).round_dp(6)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorInvoiceRecord {
    pub id: Uuid,
    pub invoice_number: String,
    pub vendor: VendorRef,
    pub series: Option<String>,
    pub number: String,
    pub invoice_date: NaiveDate,
    pub received_date: Option<NaiveDate>,
    pub due_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub subtotal: Decimal,
    pub tax_amount: Decimal,
    pub total_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub settlement: Option<InvoiceSettlement>,
    pub file: Option<CoaFile>,
    pub xml_file: Option<CoaFile>,
    pub status: InvoiceStatus,
    pub match_status: Option<MatchStatus>,
    pub notes: Option<String>,
    pub line_count: u64,
    pub gr_numbers: Vec<String>,
    pub created_by: UserRef,
    pub submitted_by: Option<UserRef>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub approved_by: Option<UserRef>,
    pub approved_at: Option<DateTime<Utc>>,
    pub rejected_by: Option<UserRef>,
    pub rejected_at: Option<DateTime<Utc>>,
    pub reject_reason: Option<String>,
    pub posted_by: Option<UserRef>,
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceGrLineRef {
    pub id: Uuid,
    pub gr_id: Uuid,
    pub gr_number: String,
    pub gr_status: StockDocStatus,
    pub line_no: i32,
    pub received_qty: Decimal,
    pub unit_cost: Decimal,
    pub lot_id: Option<Uuid>,
    pub lot_code: Option<String>,
    pub po_number: Option<String>,
    pub po_unit_price: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorInvoiceLineRecord {
    pub id: Uuid,
    pub invoice_id: Uuid,
    pub line_no: i32,
    pub line_type: InvoiceLineType,
    pub gr_line: Option<InvoiceGrLineRef>,
    pub item: Option<ItemRef>,
    pub uom_code: Option<String>,
    pub uom_name: Option<String>,
    pub conversion_factor: Option<Decimal>,
    pub description: Option<String>,
    pub qty: Decimal,
    pub qty_base: Option<Decimal>,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
    pub line_amount: Decimal,
    pub line_vat_amount: Decimal,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorInvoiceDetail {
    pub invoice: VendorInvoiceRecord,
    pub lines: Vec<VendorInvoiceLineRecord>,
    pub events: Vec<DocumentEventRecord>,
    pub xml_check: Option<InvoiceXmlCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchIssue {
    GrNotPosted(StockDocStatus),
    OtherVendor,
    NotFromPo,
    CurrencyMismatch(Currency),
    OverInvoiced {
        remaining: Decimal,
    },
    PriceVariance {
        gr_price: Decimal,
        invoice_price: Decimal,
        diff_pct: Option<Decimal>,
    },
    PoPriceVariance {
        po_price: Decimal,
        invoice_price: Decimal,
        diff_pct: Option<Decimal>,
    },
    QtyOverOrdered {
        ordered_qty_base: Decimal,
        invoiced_qty_base: Decimal,
    },
}

impl MatchIssue {
    pub fn is_blocking(&self) -> bool {
        !matches!(
            self,
            MatchIssue::PriceVariance { .. }
                | MatchIssue::PoPriceVariance { .. }
                | MatchIssue::QtyOverOrdered { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchPoLine {
    pub po_id: Uuid,
    pub po_number: String,
    pub line_no: i32,
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    pub unit_price: Decimal,
    pub uom_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchLine {
    pub line_id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub uom_code: String,
    pub po_line: Option<MatchPoLine>,
    pub gr_line: InvoiceGrLineRef,
    pub gr_currency: Currency,
    pub invoiced_elsewhere_qty: Decimal,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub price_diff_pct: Option<Decimal>,
    pub po_price_diff_pct: Option<Decimal>,
    pub issues: Vec<MatchIssue>,
}

impl MatchLine {
    pub fn is_blocked(&self) -> bool {
        self.issues.iter().any(MatchIssue::is_blocking)
    }

    pub fn has_variance(&self) -> bool {
        self.issues.iter().any(|i| !i.is_blocking())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceMatch {
    pub lines: Vec<MatchLine>,
}

impl InvoiceMatch {
    pub fn is_blocked(&self) -> bool {
        self.lines.iter().any(MatchLine::is_blocked)
    }

    pub fn status(&self) -> MatchStatus {
        if self.lines.iter().any(MatchLine::has_variance) {
            MatchStatus::Variance
        } else {
            MatchStatus::Matched
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninvoicedLine {
    pub gr_line_id: Uuid,
    pub gr_id: Uuid,
    pub gr_number: String,
    pub received_at: DateTime<Utc>,
    pub vendor: VendorRef,
    pub po_number: String,
    pub po_unit_price: Decimal,
    pub line_no: i32,
    pub item: ItemRef,
    pub uom_code: String,
    pub received_qty: Decimal,
    pub invoiced_qty: Decimal,
    pub remaining_qty: Decimal,
    pub unit_cost: Decimal,
    pub currency: Currency,
    pub lot_code: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn enums_round_trip() {
        for s in InvoiceStatus::ALL {
            assert_eq!(InvoiceStatus::from_str(s.as_str()).unwrap(), s);
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        for t in InvoiceLineType::ALL {
            assert_eq!(InvoiceLineType::from_str(t.as_str()).unwrap(), t);
        }
        for m in [MatchStatus::Matched, MatchStatus::Variance] {
            assert_eq!(MatchStatus::from_str(m.as_str()).unwrap(), m);
        }
        assert!(InvoiceStatus::from_str("OPEN").is_err());
        assert!(InvoiceStatus::PendingApproval.holds_quantity());
        assert!(InvoiceStatus::Posted.holds_quantity());
        assert!(!InvoiceStatus::Draft.holds_quantity());
        assert!(!InvoiceStatus::Cancelled.holds_quantity());
    }

    #[test]
    fn price_tolerance_is_relative_to_receipt_price() {
        assert!(!price_exceeds(d("100"), d("100"), d("0")));
        assert!(price_exceeds(d("100"), d("100.01"), d("0")));
        assert!(price_exceeds(d("100"), d("99.99"), d("0")));
        assert!(!price_exceeds(d("100"), d("102"), d("2")));
        assert!(price_exceeds(d("100"), d("102.01"), d("2")));
        assert!(!price_exceeds(d("0"), d("0"), d("5")));
        assert!(price_exceeds(d("0"), d("1"), d("5")));
        assert_eq!(price_diff_pct(d("80"), d("100")), Some(d("25")));
        assert_eq!(price_diff_pct(d("3"), d("2")), Some(d("-33.33")));
        assert_eq!(price_diff_pct(d("0"), d("2")), None);
    }

    #[test]
    fn qty_tolerance_compares_with_ordered() {
        assert!(!qty_exceeds(d("100"), d("100"), d("0")));
        assert!(qty_exceeds(d("100"), d("100.000001"), d("0")));
        assert!(!qty_exceeds(d("100"), d("105"), d("5")));
        assert!(qty_exceeds(d("100"), d("105.1"), d("5")));
    }

    #[test]
    fn issues_split_into_blocking_and_variance() {
        let variance = MatchIssue::PriceVariance {
            gr_price: d("1"),
            invoice_price: d("2"),
            diff_pct: Some(d("100")),
        };
        assert!(!variance.is_blocking());
        assert!(
            !MatchIssue::QtyOverOrdered {
                ordered_qty_base: d("1"),
                invoiced_qty_base: d("2")
            }
            .is_blocking()
        );
        assert!(MatchIssue::OverInvoiced { remaining: d("0") }.is_blocking());
        assert!(MatchIssue::NotFromPo.is_blocking());
    }

    fn line(qty: &str, inv: &str, gr: &str, rate: &str) -> CostLine {
        CostLine {
            qty: d(qty),
            qty_base: d(qty),
            invoice_price: d(inv),
            line_amount: (d(qty) * d(inv)).round_dp(2),
            gr_price: d(gr),
            gr_rate: d(rate),
        }
    }

    #[test]
    fn cost_delta_covers_price_rate_and_freight() {
        assert_eq!(
            cost_deltas(&[line("10", "105", "100", "1")], d("1"), d("0")),
            [d("50")]
        );
        assert_eq!(
            cost_deltas(&[line("2", "1", "1", "25000")], d("25100"), d("0")),
            [d("200")]
        );
        assert_eq!(
            cost_deltas(
                &[line("1", "100", "100", "1"), line("2", "100", "100", "1")],
                d("1"),
                d("30")
            ),
            [d("10"), d("20")]
        );
        assert_eq!(
            cost_deltas(&[line("3", "9.5", "10", "1")], d("1"), d("0")),
            [d("-1.5")]
        );
    }

    #[test]
    fn unit_delta_rounds_to_six_places() {
        assert_eq!(unit_cost_delta(d("50"), d("10")), d("5"));
        assert_eq!(unit_cost_delta(d("100"), d("3")), d("33.333333"));
        assert_eq!(unit_cost_delta(d("-1"), d("3")), d("-0.333333"));
        assert_eq!(unit_cost_delta(d("1"), d("0")), d("0"));
    }
}
