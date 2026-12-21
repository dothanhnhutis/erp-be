use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        currency::Currency,
        customer::CustomerRef,
        customer_invoice::CustomerInvoiceKind,
        payable::{PayableAmounts, sum_by_currency},
        vendor_payment::PaymentMethod,
    },
    errors::DomainError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerReceivable {
    pub customer: CustomerRef,
    pub currency: Currency,
    pub amounts: PayableAmounts,
}

pub fn receivable_totals(rows: &[CustomerReceivable]) -> Vec<(Currency, PayableAmounts)> {
    sum_by_currency(rows.iter().map(|r| (r.currency, &r.amounts)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivableInvoice {
    pub id: Uuid,
    pub invoice_number: String,
    pub kind: CustomerInvoiceKind,
    pub series: Option<String>,
    pub number: Option<String>,
    pub customer: CustomerRef,
    pub invoice_date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub total_amount: Decimal,
    pub paid_amount: Decimal,
    pub outstanding_amount: Decimal,
    pub days_overdue: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StatementDocKind {
    Opening,
    Invoice,
    CreditNote,
    Receipt,
}

impl StatementDocKind {
    pub const ALL: [StatementDocKind; 4] = [
        StatementDocKind::Opening,
        StatementDocKind::Invoice,
        StatementDocKind::CreditNote,
        StatementDocKind::Receipt,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StatementDocKind::Opening => "OPENING",
            StatementDocKind::Invoice => "INVOICE",
            StatementDocKind::CreditNote => "CREDIT_NOTE",
            StatementDocKind::Receipt => "RECEIPT",
        }
    }

    pub fn is_debit(self) -> bool {
        matches!(self, StatementDocKind::Opening | StatementDocKind::Invoice)
    }
}

impl std::str::FromStr for StatementDocKind {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        StatementDocKind::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or_else(|| DomainError::InvalidDocType(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementCustomer {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub address: Option<String>,
    pub tax_code: Option<String>,
    pub phone: Option<String>,
    pub contact_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementSource {
    pub date: NaiveDate,
    pub doc_kind: StatementDocKind,
    pub doc_id: Uuid,
    pub doc_number: String,
    pub series: Option<String>,
    pub number: Option<String>,
    pub reference_no: Option<String>,
    pub method: Option<PaymentMethod>,
    pub original_number: Option<String>,
    pub amount: Decimal,
}

impl StatementSource {
    fn reference(&self) -> Option<String> {
        match (self.doc_kind, &self.series, &self.number) {
            (StatementDocKind::Receipt, _, _) => self.reference_no.clone(),
            (_, Some(series), Some(number)) => Some(format!("{series} {number}")),
            (_, None, Some(number)) => Some(number.clone()),
            _ => None,
        }
    }

    fn description(&self) -> String {
        match self.doc_kind {
            StatementDocKind::Opening => "Số dư nợ đầu kỳ".to_owned(),
            StatementDocKind::Invoice => "Hoá đơn bán".to_owned(),
            StatementDocKind::CreditNote => match &self.original_number {
                Some(original) => format!("Điều chỉnh giảm cho {original}"),
                None => "Điều chỉnh giảm".to_owned(),
            },
            StatementDocKind::Receipt => match self.method {
                Some(PaymentMethod::Cash) => "Thu tiền (tiền mặt)".to_owned(),
                Some(PaymentMethod::BankTransfer) => "Thu tiền (chuyển khoản)".to_owned(),
                None => "Thu tiền".to_owned(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementEntry {
    pub date: NaiveDate,
    pub doc_kind: StatementDocKind,
    pub doc_id: Uuid,
    pub doc_number: String,
    pub reference: Option<String>,
    pub description: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub balance: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerStatement {
    pub customer: StatementCustomer,
    pub currency: Currency,
    pub currencies: Vec<Currency>,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub opening_balance: Decimal,
    pub entries: Vec<StatementEntry>,
    pub total_debit: Decimal,
    pub total_credit: Decimal,
    pub closing_balance: Decimal,
}

pub struct StatementPeriod {
    pub currency: Currency,
    pub currencies: Vec<Currency>,
    pub from: NaiveDate,
    pub to: NaiveDate,
}

impl CustomerStatement {
    pub fn build(
        customer: StatementCustomer,
        period: StatementPeriod,
        opening_balance: Decimal,
        sources: Vec<StatementSource>,
    ) -> Self {
        let mut balance = opening_balance;
        let mut total_debit = Decimal::ZERO;
        let mut total_credit = Decimal::ZERO;
        let entries = sources
            .into_iter()
            .map(|s| {
                let (debit, credit) = if s.doc_kind.is_debit() {
                    (s.amount, Decimal::ZERO)
                } else {
                    (Decimal::ZERO, s.amount)
                };
                total_debit += debit;
                total_credit += credit;
                balance += debit - credit;
                StatementEntry {
                    date: s.date,
                    doc_kind: s.doc_kind,
                    doc_id: s.doc_id,
                    reference: s.reference(),
                    description: s.description(),
                    doc_number: s.doc_number,
                    debit,
                    credit,
                    balance,
                }
            })
            .collect();
        Self {
            customer,
            currency: period.currency,
            currencies: period.currencies,
            from: period.from,
            to: period.to,
            opening_balance,
            entries,
            total_debit,
            total_credit,
            closing_balance: balance,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    fn dec(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    fn source(kind: StatementDocKind, number: &str, amount: &str) -> StatementSource {
        StatementSource {
            date: day(5),
            doc_kind: kind,
            doc_id: Uuid::nil(),
            doc_number: number.into(),
            series: None,
            number: None,
            reference_no: None,
            method: None,
            original_number: None,
            amount: dec(amount),
        }
    }

    #[test]
    fn doc_kinds_round_trip() {
        for k in StatementDocKind::ALL {
            assert_eq!(StatementDocKind::from_str(k.as_str()).unwrap(), k);
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
        }
        assert!(StatementDocKind::from_str("X").is_err());
    }

    #[test]
    fn statement_runs_the_balance_from_the_opening() {
        let customer = StatementCustomer {
            id: Uuid::nil(),
            code: "K1".into(),
            name: "Khách 1".into(),
            address: None,
            tax_code: None,
            phone: None,
            contact_name: None,
        };
        let sources = vec![
            StatementSource {
                series: Some("1C26TAA".into()),
                number: Some("123".into()),
                ..source(StatementDocKind::Invoice, "SI2612-0001", "1000")
            },
            StatementSource {
                number: Some("124".into()),
                original_number: Some("SI2612-0001".into()),
                ..source(StatementDocKind::CreditNote, "CN2612-0001", "200")
            },
            StatementSource {
                reference_no: Some("UNC-9".into()),
                method: Some(PaymentMethod::BankTransfer),
                ..source(StatementDocKind::Receipt, "RC2612-0001", "1500")
            },
            source(StatementDocKind::Opening, "AO2612-0001", "50"),
        ];
        let s = CustomerStatement::build(
            customer,
            StatementPeriod {
                currency: Currency::Vnd,
                currencies: vec![Currency::Vnd],
                from: day(1),
                to: day(31),
            },
            dec("300"),
            sources,
        );
        let balances: Vec<_> = s.entries.iter().map(|e| e.balance).collect();
        assert_eq!(
            balances,
            [dec("1300"), dec("1100"), dec("-400"), dec("-350")]
        );
        assert_eq!((s.total_debit, s.total_credit), (dec("1050"), dec("1700")));
        assert_eq!(s.closing_balance, dec("-350"));
        assert_eq!(s.entries[0].reference.as_deref(), Some("1C26TAA 123"));
        assert_eq!(s.entries[0].description, "Hoá đơn bán");
        assert_eq!(s.entries[1].reference.as_deref(), Some("124"));
        assert_eq!(s.entries[1].description, "Điều chỉnh giảm cho SI2612-0001");
        assert_eq!(s.entries[1].credit, dec("200"));
        assert_eq!(s.entries[2].reference.as_deref(), Some("UNC-9"));
        assert_eq!(s.entries[2].description, "Thu tiền (chuyển khoản)");
        assert_eq!(s.entries[3].reference, None);
        assert_eq!(s.entries[3].description, "Số dư nợ đầu kỳ");
        assert_eq!(s.entries[3].debit, dec("50"));
    }
}
