use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::entities::currency::Currency;

const PRICE_MAX: i64 = 99_999_999_999;
const LINE_AMOUNT_MAX: i64 = 9_999_999_999_999;
const MIN_KEY_CHARS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EInvoiceLineKind {
    Goods,
    Promotion,
    Discount,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EInvoiceLine {
    pub line_no: i32,
    pub kind: EInvoiceLineKind,
    pub code: Option<String>,
    pub name: Option<String>,
    pub uom: Option<String>,
    pub qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub amount: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EInvoice {
    pub seller_tax_code: Option<String>,
    pub seller_name: Option<String>,
    pub series: Option<String>,
    pub number: String,
    pub invoice_date: Option<NaiveDate>,
    pub currency: Option<String>,
    pub subtotal: Option<Decimal>,
    pub tax_amount: Option<Decimal>,
    pub total_amount: Decimal,
    pub lines: Vec<EInvoiceLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceFacts {
    pub vendor_tax_code: Option<String>,
    pub series: Option<String>,
    pub number: String,
    pub invoice_date: NaiveDate,
    pub currency: Currency,
    pub total_amount: Decimal,
    pub lines: Vec<InvoiceLineFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceLineFacts {
    pub id: Uuid,
    pub line_no: i32,
    pub names: Vec<String>,
    pub uom_code: Option<String>,
    pub uom_name: Option<String>,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlIssue {
    SellerTaxCode {
        vendor: String,
        xml: String,
    },
    Series {
        invoice: Option<String>,
        xml: String,
    },
    Number {
        invoice: String,
        xml: String,
    },
    InvoiceDate {
        invoice: NaiveDate,
        xml: NaiveDate,
    },
    Currency {
        invoice: Currency,
        xml: String,
    },
    LinePrice {
        line_no: i32,
        invoice: Decimal,
        xml: Decimal,
    },
    LineVat {
        line_no: i32,
        invoice: Decimal,
        xml: Decimal,
    },
    LineQty {
        line_no: i32,
        invoice: Decimal,
        xml: Decimal,
    },
    LineUnmatched {
        line_no: i32,
    },
    XmlLineUnmatched {
        xml_line_no: i32,
    },
    Total {
        invoice: Decimal,
        xml: Decimal,
    },
}

impl XmlIssue {
    pub fn is_blocking(&self) -> bool {
        matches!(self, XmlIssue::Total { .. } | XmlIssue::Currency { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceXmlCheck {
    pub xml: EInvoice,
    pub suggestions: Vec<(Uuid, i32)>,
    pub issues: Vec<XmlIssue>,
}

impl InvoiceXmlCheck {
    pub fn is_blocked(&self) -> bool {
        self.issues.iter().any(XmlIssue::is_blocking)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XmlPrice {
    pub unit_price: Decimal,
    pub vat_rate_pct: Option<Decimal>,
}

fn key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn tax_key(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

fn number_key(text: &str) -> String {
    let trimmed = text.trim();
    let short = trimmed.trim_start_matches('0');
    if short.is_empty() { trimmed } else { short }.to_uppercase()
}

fn same_series(invoice: &str, xml: &str) -> bool {
    let (a, b) = (key(invoice), key(xml));
    a == b || (b.len() > a.len() && b.starts_with(|c: char| c.is_ascii_digit()) && b[1..] == a)
}

impl EInvoiceLine {
    pub fn is_priced(&self) -> bool {
        matches!(
            self.kind,
            EInvoiceLineKind::Goods | EInvoiceLineKind::Promotion
        )
    }

    fn text(&self) -> String {
        key(&format!(
            "{} {}",
            self.code.as_deref().unwrap_or_default(),
            self.name.as_deref().unwrap_or_default()
        ))
    }

    pub fn net_unit_price(&self) -> Option<Decimal> {
        match (self.unit_price, self.qty, self.amount) {
            (Some(price), Some(qty), Some(amount))
                if qty > Decimal::ZERO && (price * qty - amount).abs() > Decimal::ONE =>
            {
                Some((amount / qty).round_dp(4))
            }
            (Some(price), _, _) => Some(price.round_dp(4)),
            (None, Some(qty), Some(amount)) if qty > Decimal::ZERO => {
                Some((amount / qty).round_dp(4))
            }
            _ => None,
        }
    }

    fn same_uom(&self, line: &InvoiceLineFacts) -> bool {
        self.uom.as_deref().map(key).is_some_and(|uom| {
            [&line.uom_code, &line.uom_name]
                .into_iter()
                .flatten()
                .any(|u| key(u) == uom)
        })
    }

    fn price_for(&self, line: &InvoiceLineFacts, mapped_qty: Decimal) -> Option<XmlPrice> {
        if !self.is_priced() {
            return None;
        }
        let unit_price = if self.same_uom(line) || self.qty == Some(mapped_qty) {
            self.net_unit_price()?
        } else {
            let amount = self
                .amount
                .or_else(|| Some(self.unit_price? * self.qty?))
                .filter(|_| mapped_qty > Decimal::ZERO)?;
            (amount / mapped_qty).round_dp(4)
        };
        (unit_price >= Decimal::ZERO
            && unit_price <= Decimal::from(PRICE_MAX)
            && unit_price * line.qty <= Decimal::from(LINE_AMOUNT_MAX))
        .then_some(XmlPrice {
            unit_price,
            vat_rate_pct: self.vat_rate_pct,
        })
    }
}

impl EInvoice {
    fn line(&self, line_no: i32) -> Option<&EInvoiceLine> {
        self.lines
            .iter()
            .find(|l| l.line_no == line_no && l.is_priced())
    }

    pub fn suggest(&self, lines: &[InvoiceLineFacts]) -> Vec<(Uuid, i32)> {
        let priced: Vec<(&EInvoiceLine, String)> = self
            .lines
            .iter()
            .filter(|l| l.is_priced())
            .map(|l| (l, l.text()))
            .collect();
        if let ([line], [(xml, _)]) = (lines, priced.as_slice()) {
            return vec![(line.id, xml.line_no)];
        }
        let mut picked: HashMap<Uuid, i32> = HashMap::new();
        let mut unclear: HashSet<Uuid> = HashSet::new();
        for line in lines {
            let keys: Vec<String> = line
                .names
                .iter()
                .map(|n| key(n))
                .filter(|k| k.chars().count() >= MIN_KEY_CHARS)
                .collect();
            let longest = priced
                .iter()
                .filter_map(|(xml, text)| {
                    keys.iter()
                        .filter(|k| text.contains(k.as_str()))
                        .map(|k| k.chars().count())
                        .max()
                        .map(|len| (len, *xml))
                })
                .collect::<Vec<_>>();
            let best = longest.iter().map(|(len, _)| *len).max();
            let named: Vec<&EInvoiceLine> = longest
                .iter()
                .filter(|(len, _)| Some(*len) == best)
                .map(|(_, xml)| *xml)
                .collect();
            let chosen = match named.as_slice() {
                [] => None,
                [only] => Some(*only),
                many => {
                    let same_qty: Vec<_> =
                        many.iter().filter(|x| x.qty == Some(line.qty)).collect();
                    match same_qty.as_slice() {
                        [only] => Some(**only),
                        _ => {
                            unclear.insert(line.id);
                            None
                        }
                    }
                }
            };
            if let Some(xml) = chosen {
                picked.insert(line.id, xml.line_no);
            }
        }
        let used: HashSet<i32> = picked.values().copied().collect();
        let open: Vec<&InvoiceLineFacts> = lines
            .iter()
            .filter(|l| !picked.contains_key(&l.id) && !unclear.contains(&l.id))
            .collect();
        for line in &open {
            if open.iter().filter(|o| o.qty == line.qty).count() != 1 {
                continue;
            }
            let mut same = priced
                .iter()
                .filter(|(x, _)| !used.contains(&x.line_no) && x.qty == Some(line.qty));
            if let (Some((xml, _)), None) = (same.next(), same.next()) {
                picked.insert(line.id, xml.line_no);
            }
        }
        lines
            .iter()
            .filter_map(|l| picked.get(&l.id).map(|no| (l.id, *no)))
            .collect()
    }

    pub fn prices(
        &self,
        lines: &[InvoiceLineFacts],
        mapping: &[(Uuid, i32)],
    ) -> Vec<(Uuid, i32, Option<XmlPrice>)> {
        let mut mapped: HashMap<i32, Decimal> = HashMap::new();
        for (id, no) in mapping {
            if let Some(line) = lines.iter().find(|l| l.id == *id) {
                *mapped.entry(*no).or_default() += line.qty;
            }
        }
        mapping
            .iter()
            .map(|(id, no)| {
                let price = lines
                    .iter()
                    .find(|l| l.id == *id)
                    .zip(self.line(*no))
                    .and_then(|(line, xml)| {
                        xml.price_for(line, mapped.get(no).copied().unwrap_or_default())
                    });
                (*id, *no, price)
            })
            .collect()
    }

    pub fn total_issue(&self, invoice: &InvoiceFacts) -> Option<XmlIssue> {
        if let Some(xml) = &self.currency
            && !xml.eq_ignore_ascii_case(invoice.currency.as_str())
        {
            return Some(XmlIssue::Currency {
                invoice: invoice.currency,
                xml: xml.clone(),
            });
        }
        let base = match invoice.currency {
            Currency::Vnd => Decimal::TEN,
            Currency::Usd => Decimal::new(5, 2),
        };
        let rounding: Decimal = invoice
            .lines
            .iter()
            .map(|l| l.qty * Decimal::new(1, 4))
            .sum();
        ((invoice.total_amount - self.total_amount).abs() > base + rounding).then_some(
            XmlIssue::Total {
                invoice: invoice.total_amount,
                xml: self.total_amount,
            },
        )
    }

    pub fn check(self, invoice: &InvoiceFacts) -> InvoiceXmlCheck {
        let mut issues = Vec::new();
        if let (Some(vendor), Some(xml)) = (&invoice.vendor_tax_code, &self.seller_tax_code)
            && tax_key(vendor) != tax_key(xml)
        {
            issues.push(XmlIssue::SellerTaxCode {
                vendor: vendor.clone(),
                xml: xml.clone(),
            });
        }
        if let Some(xml) = &self.series
            && !invoice
                .series
                .as_deref()
                .is_some_and(|s| same_series(s, xml))
        {
            issues.push(XmlIssue::Series {
                invoice: invoice.series.clone(),
                xml: xml.clone(),
            });
        }
        if number_key(&invoice.number) != number_key(&self.number) {
            issues.push(XmlIssue::Number {
                invoice: invoice.number.clone(),
                xml: self.number.clone(),
            });
        }
        if let Some(xml) = self.invoice_date
            && xml != invoice.invoice_date
        {
            issues.push(XmlIssue::InvoiceDate {
                invoice: invoice.invoice_date,
                xml,
            });
        }

        let suggestions = self.suggest(&invoice.lines);
        let mut mapped: HashMap<i32, (i32, Decimal, bool)> = HashMap::new();
        for (id, no, price) in self.prices(&invoice.lines, &suggestions) {
            let Some(line) = invoice.lines.iter().find(|l| l.id == id) else {
                continue;
            };
            if let Some(price) = price {
                if price.unit_price != line.unit_price {
                    issues.push(XmlIssue::LinePrice {
                        line_no: line.line_no,
                        invoice: line.unit_price,
                        xml: price.unit_price,
                    });
                }
                if let Some(vat) = price.vat_rate_pct
                    && vat != line.vat_rate_pct
                {
                    issues.push(XmlIssue::LineVat {
                        line_no: line.line_no,
                        invoice: line.vat_rate_pct,
                        xml: vat,
                    });
                }
            }
            let same_uom = self.line(no).is_some_and(|x| x.same_uom(line));
            let entry = mapped
                .entry(no)
                .or_insert((line.line_no, Decimal::ZERO, true));
            entry.1 += line.qty;
            entry.2 &= same_uom;
        }
        for xml in self.lines.iter().filter(|l| l.is_priced()) {
            match (mapped.get(&xml.line_no), xml.qty) {
                (Some((line_no, qty, true)), Some(xml_qty)) if *qty != xml_qty => {
                    issues.push(XmlIssue::LineQty {
                        line_no: *line_no,
                        invoice: *qty,
                        xml: xml_qty,
                    });
                }
                (None, _) if xml.amount.is_some_and(|a| !a.is_zero()) => {
                    issues.push(XmlIssue::XmlLineUnmatched {
                        xml_line_no: xml.line_no,
                    });
                }
                _ => {}
            }
        }
        for line in &invoice.lines {
            if !suggestions.iter().any(|(id, _)| *id == line.id) {
                issues.push(XmlIssue::LineUnmatched {
                    line_no: line.line_no,
                });
            }
        }
        issues.extend(self.total_issue(invoice));
        InvoiceXmlCheck {
            xml: self,
            suggestions,
            issues,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn xml_line(no: i32, name: &str, uom: &str, qty: &str, price: &str) -> EInvoiceLine {
        EInvoiceLine {
            line_no: no,
            kind: EInvoiceLineKind::Goods,
            code: Some(format!("NCC-{no}")),
            name: Some(name.into()),
            uom: Some(uom.into()),
            qty: Some(d(qty)),
            unit_price: Some(d(price)),
            amount: Some(d(qty) * d(price)),
            vat_rate_pct: Some(d("8")),
        }
    }

    fn line(no: i32, name: &str, qty: &str, price: &str) -> InvoiceLineFacts {
        InvoiceLineFacts {
            id: Uuid::from_u128(no as u128),
            line_no: no,
            names: vec![format!("ICHRM-{no:04}"), name.into()],
            uom_code: Some("KG".into()),
            uom_name: Some("Kilôgam".into()),
            qty: d(qty),
            unit_price: d(price),
            vat_rate_pct: d("8"),
        }
    }

    fn xml(lines: Vec<EInvoiceLine>) -> EInvoice {
        let subtotal: Decimal = lines.iter().filter_map(|l| l.amount).sum();
        let tax = subtotal * d("0.08");
        EInvoice {
            seller_tax_code: Some("0312345678".into()),
            seller_name: None,
            series: Some("1C26TAA".into()),
            number: "4321".into(),
            invoice_date: NaiveDate::from_ymd_opt(2026, 12, 30),
            currency: Some("VND".into()),
            subtotal: Some(subtotal),
            tax_amount: Some(tax),
            total_amount: subtotal + tax,
            lines,
        }
    }

    fn invoice(lines: Vec<InvoiceLineFacts>) -> InvoiceFacts {
        InvoiceFacts {
            vendor_tax_code: Some("0312345678".into()),
            series: Some("1C26TAA".into()),
            number: "0004321".into(),
            invoice_date: NaiveDate::from_ymd_opt(2026, 12, 30).unwrap(),
            currency: Currency::Vnd,
            total_amount: lines.iter().map(|l| l.qty * l.unit_price * d("1.08")).sum(),
            lines,
        }
    }

    fn two() -> EInvoice {
        xml(vec![
            xml_line(1, "Silica (AB-SILK 200S)", "KG", "144", "250000"),
            xml_line(2, "Silica (AB-SILK 300S)", "Kg", "200", "250000"),
        ])
    }

    #[test]
    fn placeholder_price_is_reported_and_blocks() {
        let check = two().check(&invoice(vec![
            line(1, "AB-SILK 200S", "144", "1"),
            line(2, "AB-SILK 300S", "200", "1"),
        ]));
        assert!(check.is_blocked());
        assert_eq!(
            check.issues,
            [
                XmlIssue::LinePrice {
                    line_no: 1,
                    invoice: d("1"),
                    xml: d("250000")
                },
                XmlIssue::LinePrice {
                    line_no: 2,
                    invoice: d("1"),
                    xml: d("250000")
                },
                XmlIssue::Total {
                    invoice: d("371.52"),
                    xml: d("92880000.00")
                },
            ]
        );
    }

    #[test]
    fn matching_invoice_has_no_issue() {
        let mut inv = invoice(vec![
            line(1, "AB-SILK 200S", "144", "250000"),
            line(2, "AB-SILK 300S", "200", "250000"),
        ]);
        assert_eq!(two().check(&inv).issues, []);
        inv.series = Some("C26TAA".into());
        inv.total_amount += d("9");
        assert_eq!(two().check(&inv).issues, []);
        inv.total_amount += d("2");
        assert!(two().check(&inv).is_blocked());
    }

    #[test]
    fn header_differences_warn_without_blocking() {
        let mut inv = invoice(vec![
            line(1, "AB-SILK 200S", "144", "250000"),
            line(2, "AB-SILK 300S", "200", "250000"),
        ]);
        inv.vendor_tax_code = Some("0399999999".into());
        inv.series = None;
        inv.number = "4322".into();
        inv.invoice_date = NaiveDate::from_ymd_opt(2026, 12, 29).unwrap();
        let check = two().check(&inv);
        assert_eq!(check.issues.len(), 4);
        assert!(!check.is_blocked());
        inv.currency = Currency::Usd;
        assert!(two().check(&inv).is_blocked());
    }

    #[test]
    fn lines_match_by_name_then_by_quantity() {
        let source = two();
        let lines = [
            line(1, "AB-SILK 300S", "200", "1"),
            line(2, "Tên riêng của xưởng", "144", "1"),
        ];
        assert_eq!(source.suggest(&lines), [(lines[0].id, 2), (lines[1].id, 1)]);
        let same_qty = xml(vec![
            xml_line(1, "Hàng A", "KG", "10", "5"),
            xml_line(2, "Hàng B", "KG", "10", "6"),
        ]);
        let lines = [line(1, "Khác 1", "10", "1"), line(2, "Khác 2", "10", "1")];
        assert_eq!(same_qty.suggest(&lines), []);
        let check = same_qty.check(&invoice(lines.to_vec()));
        assert!(
            check
                .issues
                .contains(&XmlIssue::LineUnmatched { line_no: 1 })
        );
        assert!(
            check
                .issues
                .contains(&XmlIssue::XmlLineUnmatched { xml_line_no: 2 })
        );
    }

    #[test]
    fn longer_name_wins_over_its_prefix() {
        let source = xml(vec![
            xml_line(1, "GLYCERIN", "KG", "10", "5"),
            xml_line(2, "GLYCERIN USP", "KG", "20", "6"),
        ]);
        let mut long = line(1, "Glycerin USP", "15", "1");
        long.names.push("Glycerin".into());
        assert_eq!(source.suggest(&[long, line(2, "zzzz", "99", "1")])[0].1, 2);
    }

    #[test]
    fn split_lots_share_one_xml_line_and_other_units_use_the_amount() {
        let source = xml(vec![
            xml_line(1, "Silica (AB-SILK 200S)", "KG", "144", "250000"),
            xml_line(2, "Bột thơm", "Bao", "4", "500000"),
        ]);
        let lines = [
            line(1, "AB-SILK 200S", "100", "1"),
            line(2, "AB-SILK 200S", "44", "1"),
            line(3, "Bột thơm", "80", "1"),
            line(4, "Bột thơm", "20", "1"),
        ];
        let mapping = source.suggest(&lines);
        assert_eq!(
            mapping.iter().map(|m| m.1).collect::<Vec<_>>(),
            [1, 1, 2, 2]
        );
        let prices: Vec<_> = source
            .prices(&lines, &mapping)
            .into_iter()
            .map(|(_, _, p)| p.unwrap().unit_price)
            .collect();
        assert_eq!(prices, [d("250000"), d("250000"), d("20000"), d("20000")]);
    }

    #[test]
    fn line_discount_lowers_the_unit_price() {
        let mut discounted = xml_line(1, "A", "KG", "10", "100");
        discounted.amount = Some(d("900"));
        assert_eq!(discounted.net_unit_price(), Some(d("90")));
        discounted.kind = EInvoiceLineKind::Discount;
        let source = xml(vec![discounted]);
        let lines = [line(1, "A", "10", "1")];
        assert_eq!(
            source.prices(&lines, &[(lines[0].id, 1)]),
            [(lines[0].id, 1, None)]
        );
    }
}
