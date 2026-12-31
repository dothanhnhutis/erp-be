use chrono::NaiveDate;
use domain::entities::einvoice::{EInvoice, EInvoiceLine, EInvoiceLineKind};
use quick_xml::{Reader, events::Event};
use rust_decimal::Decimal;

const MAX_LINES: usize = 2000;
const MAX_DEPTH: usize = 64;
const MAX_AMOUNT: i64 = 9_999_999_999_999;

#[derive(Default)]
struct Header {
    form: Option<String>,
    symbol: Option<String>,
    number: Option<String>,
    date: Option<String>,
    currency: Option<String>,
    seller_tax_code: Option<String>,
    seller_name: Option<String>,
    subtotal: Option<String>,
    tax_amount: Option<String>,
    total_amount: Option<String>,
}

#[derive(Default)]
struct Line {
    kind: Option<String>,
    code: Option<String>,
    name: Option<String>,
    uom: Option<String>,
    qty: Option<String>,
    unit_price: Option<String>,
    amount: Option<String>,
    vat: Option<String>,
}

fn decimal(text: Option<String>) -> Option<Decimal> {
    let value: Decimal = text?.trim().parse().ok()?;
    (value.abs() <= Decimal::from(MAX_AMOUNT)).then_some(value.normalize())
}

fn vat_rate(text: Option<String>) -> Option<Decimal> {
    let text = text?.trim().to_uppercase();
    if text.starts_with('K') {
        return Some(Decimal::ZERO);
    }
    let rate: Decimal = match text.strip_suffix('%') {
        Some(pct) => pct.trim().parse().ok()?,
        None => {
            let raw: Decimal = text.parse().ok()?;
            if raw < Decimal::ONE {
                raw * Decimal::ONE_HUNDRED
            } else {
                raw
            }
        }
    };
    (rate >= Decimal::ZERO && rate <= Decimal::ONE_HUNDRED).then_some(rate.round_dp(2).normalize())
}

fn date(text: Option<String>) -> Option<NaiveDate> {
    let text = text?;
    NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()
}

fn short(text: Option<String>, max: usize) -> Option<String> {
    text.map(|t| t.chars().take(max).collect())
}

impl Header {
    fn set(&mut self, path: &[String], text: String) {
        let slot = match path {
            [.., a, b] if a == "TTChung" => match b.as_str() {
                "KHMSHDon" => &mut self.form,
                "KHHDon" => &mut self.symbol,
                "SHDon" => &mut self.number,
                "NLap" => &mut self.date,
                "DVTTe" => &mut self.currency,
                _ => return,
            },
            [.., root, a, b] if root == "NDHDon" && a == "NBan" => match b.as_str() {
                "MST" => &mut self.seller_tax_code,
                "Ten" => &mut self.seller_name,
                _ => return,
            },
            [.., root, a, b] if root == "NDHDon" && a == "TToan" => match b.as_str() {
                "TgTCThue" => &mut self.subtotal,
                "TgTThue" => &mut self.tax_amount,
                "TgTTTBSo" => &mut self.total_amount,
                _ => return,
            },
            _ => return,
        };
        slot.get_or_insert(text);
    }
}

impl Line {
    fn set(&mut self, tag: &str, text: String) {
        let slot = match tag {
            "TChat" => &mut self.kind,
            "MHHDVu" => &mut self.code,
            "THHDVu" => &mut self.name,
            "DVTinh" => &mut self.uom,
            "SLuong" => &mut self.qty,
            "DGia" => &mut self.unit_price,
            "ThTien" => &mut self.amount,
            "TSuat" => &mut self.vat,
            _ => return,
        };
        slot.get_or_insert(text);
    }

    fn into_line(self, line_no: i32) -> EInvoiceLine {
        EInvoiceLine {
            line_no,
            kind: match self.kind.as_deref().map(str::trim) {
                Some("2") => EInvoiceLineKind::Promotion,
                Some("3") => EInvoiceLineKind::Discount,
                Some("4") => EInvoiceLineKind::Note,
                _ => EInvoiceLineKind::Goods,
            },
            code: short(self.code, 100),
            name: short(self.name, 500),
            uom: short(self.uom, 50),
            qty: decimal(self.qty),
            unit_price: decimal(self.unit_price),
            amount: decimal(self.amount),
            vat_rate_pct: vat_rate(self.vat),
        }
    }
}

pub fn parse(bytes: &[u8]) -> Option<EInvoice> {
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).ok()?;
    let mut reader = Reader::from_str(text);
    let mut path: Vec<String> = Vec::new();
    let mut value = String::new();
    let mut header = Header::default();
    let mut line: Option<Line> = None;
    let mut lines: Vec<EInvoiceLine> = Vec::new();
    let mut closed = false;
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => {
                let tag = e.local_name().as_ref().to_owned();
                if path.len() >= MAX_DEPTH {
                    return None;
                }
                if tag == "HHDVu" {
                    line = Some(Line::default());
                }
                path.push(tag);
                value.clear();
            }
            Event::Text(t) => value.push_str(&t.xml10_content()),
            Event::CData(t) => value.push_str(&t.xml10_content()),
            Event::GeneralRef(r) => {
                if let Some(c) = r.resolve_char_ref().ok()? {
                    value.push(c);
                } else if let Some(s) =
                    quick_xml::escape::resolve_predefined_entity(&r.xml10_content())
                {
                    value.push_str(s);
                }
            }
            Event::End(_) => {
                let text = value.trim().to_owned();
                value.clear();
                if !closed && !text.is_empty() {
                    match (&mut line, path.as_slice()) {
                        (Some(line), [.., a, tag]) if a == "HHDVu" => line.set(tag, text),
                        _ => header.set(&path, text),
                    }
                }
                match path.pop()?.as_str() {
                    "HHDVu" => {
                        if let Some(done) = line.take()
                            && !closed
                        {
                            if lines.len() >= MAX_LINES {
                                return None;
                            }
                            lines.push(done.into_line(lines.len() as i32 + 1));
                        }
                    }
                    "DLHDon" => closed = true,
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !path.is_empty() {
        return None;
    }
    let series = match (header.form, header.symbol) {
        (form, Some(symbol)) => Some(format!("{}{symbol}", form.unwrap_or_default())),
        (_, None) => None,
    };
    Some(EInvoice {
        seller_tax_code: short(header.seller_tax_code, 50),
        seller_name: short(header.seller_name, 500),
        series: short(series, 50),
        number: short(header.number, 50)?,
        invoice_date: date(header.date),
        currency: short(header.currency, 10),
        subtotal: decimal(header.subtotal),
        tax_amount: decimal(header.tax_amount),
        total_amount: decimal(header.total_amount)?,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    pub const SAMPLE: &str = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
        <HDon><DLHDon Id=\"x\"><TTChung><PBan>2.1.0</PBan><KHMSHDon>1</KHMSHDon>\
        <KHHDon>C26TAA</KHHDon><SHDon>4321</SHDon><NLap>2026-12-30</NLap><DVTTe>VND</DVTTe>\
        <TTKhac><TTin><TTruong>SHDon</TTruong><DLieu>999</DLieu></TTin></TTKhac></TTChung>\
        <NDHDon><NBan><Ten>CÔNG TY A &amp; B</Ten><MST>0312345678</MST></NBan>\
        <NMua><Ten>XƯỞNG</Ten><MST>0300000000</MST></NMua><DSHHDVu>\
        <HHDVu><TChat>1</TChat><STT>1</STT><MHHDVu>C1</MHHDVu>\
        <THHDVu>Silica (AB-SILK 200S)</THHDVu><DVTinh>KG</DVTinh><SLuong>144</SLuong>\
        <DGia>250000</DGia><STCKhau /><TSuat>8%</TSuat><ThTien>36000000.00</ThTien>\
        <TTKhac><TTin><TTruong>Amount</TTruong><DLieu>38880000.0</DLieu></TTin></TTKhac></HHDVu>\
        <HHDVu><TChat>4</TChat><THHDVu><![CDATA[Ghi chú <giao>]]></THHDVu><TSuat>KCT</TSuat></HHDVu>\
        </DSHHDVu><TToan><THTTLTSuat><LTSuat><TSuat>8%</TSuat><ThTien>1</ThTien></LTSuat></THTTLTSuat>\
        <TgTCThue>36000000</TgTCThue><TgTThue>2880000.0000</TgTThue>\
        <TgTTTBSo>38880000.00</TgTTTBSo></TToan></NDHDon></DLHDon>\
        <DSCKS><NBan><Signature><MST>1</MST></Signature></NBan></DSCKS></HDon>";

    #[test]
    fn reads_the_standard_layout() {
        let e = parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(e.seller_tax_code.as_deref(), Some("0312345678"));
        assert_eq!(e.seller_name.as_deref(), Some("CÔNG TY A & B"));
        assert_eq!(e.series.as_deref(), Some("1C26TAA"));
        assert_eq!(e.number, "4321");
        assert_eq!(e.invoice_date, NaiveDate::from_ymd_opt(2026, 12, 30));
        assert_eq!(e.subtotal, Some(d("36000000")));
        assert_eq!(e.tax_amount, Some(d("2880000")));
        assert_eq!(e.total_amount, d("38880000"));
        assert_eq!(e.lines.len(), 2);
        let first = &e.lines[0];
        assert_eq!(first.name.as_deref(), Some("Silica (AB-SILK 200S)"));
        assert_eq!(first.uom.as_deref(), Some("KG"));
        assert_eq!(first.qty, Some(d("144")));
        assert_eq!(first.unit_price, Some(d("250000")));
        assert_eq!(first.amount, Some(d("36000000")));
        assert_eq!(first.vat_rate_pct, Some(d("8")));
        assert_eq!(e.lines[1].kind, EInvoiceLineKind::Note);
        assert_eq!(e.lines[1].name.as_deref(), Some("Ghi chú <giao>"));
        assert_eq!(e.lines[1].vat_rate_pct, Some(Decimal::ZERO));
    }

    #[test]
    fn wrapped_and_prefixed_documents_are_read() {
        let body = SAMPLE
            .split_once("?>")
            .unwrap()
            .1
            .replace("<HDon>", "<TDiep><DLieu><HDon>")
            .replace("</HDon>", "</HDon></DLieu></TDiep>")
            .replace("<TTChung>", "<a:TTChung xmlns:a=\"u\">")
            .replace("</TTChung>", "</a:TTChung>");
        assert_eq!(parse(body.as_bytes()).unwrap().number, "4321");
    }

    #[test]
    fn other_xml_is_not_an_invoice() {
        assert_eq!(parse(b"<x><y>1</y></x>"), None);
        assert_eq!(parse(b"<HDon><DLHDon>"), None);
        assert_eq!(parse(b"<a></b>"), None);
        assert_eq!(
            parse(SAMPLE.replace("38880000.00", "khong phai so").as_bytes()),
            None
        );
        let deep = "<a>".repeat(100);
        assert_eq!(parse(deep.as_bytes()), None);
    }

    #[test]
    fn vat_rates_are_normalised() {
        for (text, rate) in [
            ("8%", Some("8")),
            ("10 %", Some("10")),
            ("0.08", Some("8")),
            ("5", Some("5")),
            ("0", Some("0")),
            ("KKKNT", Some("0")),
            ("abc", None),
            ("150%", None),
        ] {
            assert_eq!(vat_rate(Some(text.into())), rate.map(d), "{text}");
        }
    }
}
