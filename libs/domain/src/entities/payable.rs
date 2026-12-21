use chrono::{Days, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::entities::{currency::Currency, vendor::VendorRef};

pub const DUE_SOON_DAYS: u64 = 7;

pub fn due_soon_until(today: NaiveDate) -> NaiveDate {
    today + Days::new(DUE_SOON_DAYS)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum InvoicePaymentStatus {
    Unpaid,
    Partial,
    Paid,
}

impl InvoicePaymentStatus {
    pub fn of(total: Decimal, paid: Decimal) -> Self {
        if paid >= total {
            InvoicePaymentStatus::Paid
        } else if paid.is_zero() {
            InvoicePaymentStatus::Unpaid
        } else {
            InvoicePaymentStatus::Partial
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvoiceSettlement {
    pub paid_amount: Decimal,
    pub outstanding_amount: Decimal,
    pub payment_status: InvoicePaymentStatus,
}

impl InvoiceSettlement {
    pub fn of(total: Decimal, paid: Decimal) -> Self {
        Self {
            paid_amount: paid,
            outstanding_amount: total - paid,
            payment_status: InvoicePaymentStatus::of(total, paid),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PayableAmounts {
    pub outstanding: Decimal,
    pub not_due: Decimal,
    pub overdue_1_30: Decimal,
    pub overdue_31_60: Decimal,
    pub overdue_61_90: Decimal,
    pub overdue_over_90: Decimal,
    pub no_due_date: Decimal,
    pub advance: Decimal,
}

impl PayableAmounts {
    pub fn net(&self) -> Decimal {
        self.outstanding - self.advance
    }

    pub fn add(&mut self, other: &PayableAmounts) {
        self.outstanding += other.outstanding;
        self.not_due += other.not_due;
        self.overdue_1_30 += other.overdue_1_30;
        self.overdue_31_60 += other.overdue_31_60;
        self.overdue_61_90 += other.overdue_61_90;
        self.overdue_over_90 += other.overdue_over_90;
        self.no_due_date += other.no_due_date;
        self.advance += other.advance;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorPayable {
    pub vendor: VendorRef,
    pub currency: Currency,
    pub amounts: PayableAmounts,
}

pub fn totals_by_currency(rows: &[VendorPayable]) -> Vec<(Currency, PayableAmounts)> {
    sum_by_currency(rows.iter().map(|r| (r.currency, &r.amounts)))
}

pub fn sum_by_currency<'a>(
    rows: impl Iterator<Item = (Currency, &'a PayableAmounts)> + Clone,
) -> Vec<(Currency, PayableAmounts)> {
    [Currency::Vnd, Currency::Usd]
        .into_iter()
        .filter_map(|currency| {
            let mut found = false;
            let mut total = PayableAmounts::default();
            for (_, amounts) in rows.clone().filter(|(c, _)| *c == currency) {
                found = true;
                total.add(amounts);
            }
            found.then_some((currency, total))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayableInvoice {
    pub id: Uuid,
    pub invoice_number: String,
    pub series: Option<String>,
    pub number: String,
    pub vendor: VendorRef,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub total_amount: Decimal,
    pub paid_amount: Decimal,
    pub outstanding_amount: Decimal,
    pub days_overdue: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueGroup {
    pub count: u64,
    pub totals: Vec<(Currency, Decimal)>,
    pub invoices: Vec<PayableInvoice>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueDigest {
    pub date: NaiveDate,
    pub overdue: DueGroup,
    pub due_soon: DueGroup,
}

impl DueDigest {
    pub fn is_empty(&self) -> bool {
        self.overdue.count == 0 && self.due_soon.count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn payment_status_follows_paid_amount() {
        let of = |total: &str, paid: &str| InvoicePaymentStatus::of(dec(total), dec(paid));
        assert_eq!(of("100", "0"), InvoicePaymentStatus::Unpaid);
        assert_eq!(of("100", "0.01"), InvoicePaymentStatus::Partial);
        assert_eq!(of("100", "99.99"), InvoicePaymentStatus::Partial);
        assert_eq!(of("100", "100.00"), InvoicePaymentStatus::Paid);
        assert_eq!(of("0", "0"), InvoicePaymentStatus::Paid);
        assert_eq!(
            InvoiceSettlement::of(dec("100"), dec("30")).outstanding_amount,
            dec("70")
        );
    }

    #[test]
    fn totals_never_mix_currencies() {
        let row = |currency, outstanding: &str, advance: &str| VendorPayable {
            vendor: VendorRef {
                id: Uuid::nil(),
                code: "V1".into(),
                name: "NCC 1".into(),
                is_active: true,
            },
            currency,
            amounts: PayableAmounts {
                outstanding: dec(outstanding),
                not_due: dec(outstanding),
                advance: dec(advance),
                ..PayableAmounts::default()
            },
        };
        let totals = totals_by_currency(&[
            row(Currency::Usd, "10.5", "20"),
            row(Currency::Vnd, "1000", "0"),
            row(Currency::Vnd, "500", "200"),
        ]);
        assert_eq!(totals.len(), 2);
        assert_eq!(totals[0].0, Currency::Vnd);
        assert_eq!(totals[0].1.outstanding, dec("1500"));
        assert_eq!(totals[0].1.net(), dec("1300"));
        assert_eq!(totals[1].0, Currency::Usd);
        assert_eq!(totals[1].1.net(), dec("-9.5"));
        assert!(totals_by_currency(&[]).is_empty());
    }
}
