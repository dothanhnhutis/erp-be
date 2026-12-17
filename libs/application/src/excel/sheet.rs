use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, NaiveDateTime, SubsecRound, Utc};
use domain::entities::stock::{DatePrecision, PartialDate};
use rust_decimal::Decimal;
use rust_xlsxwriter::{Format, FormatAlign, Workbook, Worksheet, XlsxError};

const MAX_CELL_UNITS: usize = 32_767;
const MAX_NUMBER_SCALE: usize = 10;
const EXCEL_YEARS: std::ops::RangeInclusive<i32> = 1901..=9999;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Empty,
    Text(String),
    Number(Decimal),
    Money(Decimal),
    Date(NaiveDate),
    Month(NaiveDate),
    DateTime(NaiveDateTime),
}

pub struct Text(Option<String>);

impl From<String> for Text {
    fn from(s: String) -> Self {
        Text(Some(s))
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Self {
        Text(Some(s.to_owned()))
    }
}

impl From<Option<String>> for Text {
    fn from(s: Option<String>) -> Self {
        Text(s)
    }
}

pub struct Column<T> {
    title: &'static str,
    width: f64,
    numeric: bool,
    cell: Box<dyn Fn(&T) -> Cell + Send>,
}

fn optional<V>(value: Option<V>, cell: impl Fn(V) -> Cell) -> Cell {
    value.map_or(Cell::Empty, cell)
}

impl<T> Column<T> {
    fn new(
        title: &'static str,
        width: f64,
        numeric: bool,
        cell: impl Fn(&T) -> Cell + Send + 'static,
    ) -> Self {
        Self {
            title,
            width,
            numeric,
            cell: Box::new(cell),
        }
    }

    pub fn text<V: Into<Text>>(
        title: &'static str,
        width: f64,
        value: impl Fn(&T) -> V + Send + 'static,
    ) -> Self {
        Self::new(title, width, false, move |row| {
            optional(value(row).into().0, Cell::Text)
        })
    }

    pub fn number<V: Into<Option<Decimal>>>(
        title: &'static str,
        width: f64,
        value: impl Fn(&T) -> V + Send + 'static,
    ) -> Self {
        Self::new(title, width, true, move |row| {
            optional(value(row).into(), Cell::Number)
        })
    }

    pub fn money<V: Into<Option<Decimal>>>(
        title: &'static str,
        width: f64,
        value: impl Fn(&T) -> V + Send + 'static,
    ) -> Self {
        Self::new(title, width, true, move |row| {
            optional(value(row).into(), Cell::Money)
        })
    }

    pub fn date<V: Into<Option<NaiveDate>>>(
        title: &'static str,
        width: f64,
        value: impl Fn(&T) -> V + Send + 'static,
    ) -> Self {
        Self::new(title, width, false, move |row| {
            optional(value(row).into(), Cell::Date)
        })
    }

    pub fn partial_date<V: Into<Option<PartialDate>>>(
        title: &'static str,
        width: f64,
        value: impl Fn(&T) -> V + Send + 'static,
    ) -> Self {
        Self::new(title, width, false, move |row| {
            optional(value(row).into(), |d| match d.precision() {
                DatePrecision::Day => Cell::Date(d.date()),
                DatePrecision::Month => Cell::Month(d.date()),
            })
        })
    }

    pub fn datetime<V: Into<Option<DateTime<Utc>>>>(
        title: &'static str,
        width: f64,
        value: impl Fn(&T) -> V + Send + 'static,
    ) -> Self {
        Self::new(title, width, false, move |row| {
            optional(value(row).into(), |t| Cell::DateTime(vietnam_time(t)))
        })
    }
}

fn vietnam_time(t: DateTime<Utc>) -> NaiveDateTime {
    let vn = FixedOffset::east_opt(7 * 3600).expect("UTC+7 hợp lệ");
    t.with_timezone(&vn).naive_local().trunc_subsecs(0)
}

type WriteSheet = Box<dyn FnOnce(&mut Worksheet, &Formats) -> Result<(), XlsxError> + Send>;

pub struct Sheet {
    name: &'static str,
    write: WriteSheet,
}

impl Sheet {
    pub fn new<T: Send + 'static>(
        name: &'static str,
        columns: Vec<Column<T>>,
        rows: Vec<T>,
    ) -> Self {
        Self {
            name,
            write: Box::new(move |sheet, formats| write_rows(sheet, formats, &columns, rows)),
        }
    }
}

struct Formats {
    header: Format,
    header_number: Format,
    text: Format,
    guarded_text: Format,
    date: Format,
    month: Format,
    datetime: Format,
    numbers: Vec<Format>,
    cents: Format,
}

impl Formats {
    fn new() -> Self {
        let header = Format::new()
            .set_bold()
            .set_text_wrap()
            .set_align(FormatAlign::VerticalCenter)
            .set_background_color("#E7EEF7");
        let of = |pattern: &str| Format::new().set_num_format(pattern);
        Self {
            header_number: header.clone().set_align(FormatAlign::Right),
            header,
            text: of("@"),
            guarded_text: of("@").set_quote_prefix(),
            date: of("dd/mm/yyyy"),
            month: of("mm/yyyy"),
            datetime: of("dd/mm/yyyy hh:mm:ss"),
            numbers: (0..=MAX_NUMBER_SCALE)
                .map(|scale| match scale {
                    0 => of("#,##0"),
                    _ => of(&format!("#,##0.{}", "0".repeat(scale))),
                })
                .collect(),
            cents: of("#,##0.00"),
        }
    }

    fn number(&self, value: Decimal) -> &Format {
        &self.numbers[(value.normalize().scale() as usize).min(MAX_NUMBER_SCALE)]
    }

    fn money(&self, value: Decimal) -> &Format {
        match value.normalize().scale() {
            1 | 2 => &self.cents,
            _ => self.number(value),
        }
    }
}

fn to_f64(value: Decimal) -> f64 {
    value
        .normalize()
        .to_string()
        .parse()
        .expect("số thập phân luôn đọc được thành f64")
}

fn fit_cell(text: String) -> String {
    if text.encode_utf16().count() <= MAX_CELL_UNITS {
        return text;
    }
    let mut units = 1;
    let mut out: String = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= MAX_CELL_UNITS
        })
        .collect();
    out.push('…');
    out
}

fn looks_like_formula(text: &str) -> bool {
    text.starts_with(['=', '+', '-', '@', '\t', '\r'])
}

fn write_text(
    sheet: &mut Worksheet,
    formats: &Formats,
    row: u32,
    col: u16,
    text: String,
) -> Result<(), XlsxError> {
    let format = if looks_like_formula(&text) {
        &formats.guarded_text
    } else {
        &formats.text
    };
    sheet.write_string_with_format(row, col, fit_cell(text), format)?;
    Ok(())
}

fn write_cell(
    sheet: &mut Worksheet,
    formats: &Formats,
    row: u32,
    col: u16,
    cell: Cell,
) -> Result<(), XlsxError> {
    let in_range = |year: i32| EXCEL_YEARS.contains(&year);
    match cell {
        Cell::Empty => {}
        Cell::Text(text) if text.is_empty() => {}
        Cell::Text(text) => write_text(sheet, formats, row, col, text)?,
        Cell::Number(n) => {
            sheet.write_number_with_format(row, col, to_f64(n), formats.number(n))?;
        }
        Cell::Money(n) => {
            sheet.write_number_with_format(row, col, to_f64(n), formats.money(n))?;
        }
        Cell::Date(d) if in_range(d.year()) => {
            sheet.write_datetime_with_format(row, col, d, &formats.date)?;
        }
        Cell::Month(d) if in_range(d.year()) => {
            sheet.write_datetime_with_format(row, col, d, &formats.month)?;
        }
        Cell::DateTime(t) if in_range(t.year()) => {
            sheet.write_datetime_with_format(row, col, t, &formats.datetime)?;
        }
        Cell::Date(d) => write_text(sheet, formats, row, col, d.format("%d/%m/%Y").to_string())?,
        Cell::Month(d) => write_text(sheet, formats, row, col, d.format("%m/%Y").to_string())?,
        Cell::DateTime(t) => {
            let text = t.format("%d/%m/%Y %H:%M:%S").to_string();
            write_text(sheet, formats, row, col, text)?;
        }
    }
    Ok(())
}

fn write_rows<T>(
    sheet: &mut Worksheet,
    formats: &Formats,
    columns: &[Column<T>],
    rows: Vec<T>,
) -> Result<(), XlsxError> {
    for (col, column) in (0u16..).zip(columns) {
        let header = if column.numeric {
            &formats.header_number
        } else {
            &formats.header
        };
        sheet.set_column_width(col, column.width)?;
        sheet.write_string_with_format(0, col, column.title, header)?;
    }
    let mut last_row = 0;
    for (row, record) in (1u32..).zip(rows) {
        for (col, column) in (0u16..).zip(columns) {
            write_cell(sheet, formats, row, col, (column.cell)(&record))?;
        }
        last_row = row;
    }
    sheet.set_freeze_panes(1, 0)?;
    if let Some(last_col) = u16::try_from(columns.len())
        .ok()
        .and_then(|n| n.checked_sub(1))
    {
        sheet.autofilter(0, 0, last_row, last_col)?;
    }
    Ok(())
}

pub(super) fn render(sheets: Vec<Sheet>) -> Result<Vec<u8>, XlsxError> {
    let formats = Formats::new();
    let mut workbook = Workbook::new();
    for Sheet { name, write } in sheets {
        let worksheet = workbook.add_worksheet().set_name(name)?;
        write(worksheet, &formats)?;
    }
    workbook.save_to_buffer()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use calamine::{Data, Range, Reader, Xlsx};
    use chrono::TimeZone;

    use super::*;

    #[derive(Clone)]
    struct Row {
        text: Option<String>,
        number: Option<Decimal>,
        day: Option<NaiveDate>,
        at: Option<DateTime<Utc>>,
    }

    fn row(text: &str) -> Row {
        Row {
            text: Some(text.into()),
            number: None,
            day: None,
            at: None,
        }
    }

    fn columns() -> Vec<Column<Row>> {
        vec![
            Column::text("Tên hàng", 30.0, |r: &Row| r.text.clone()),
            Column::number("Số lượng", 14.0, |r: &Row| r.number),
            Column::money("Giá trị", 18.0, |r: &Row| r.number),
            Column::date("Ngày", 12.0, |r: &Row| r.day),
            Column::datetime("Thời điểm", 20.0, |r: &Row| r.at),
            Column::partial_date("Hạn dùng", 12.0, |r: &Row| {
                r.day
                    .and_then(|d| PartialDate::parse(&d.format("%Y-%m").to_string()).ok())
            }),
        ]
    }

    fn render_rows(rows: Vec<Row>) -> Vec<u8> {
        render(vec![Sheet::new("Báo cáo", columns(), rows)]).unwrap()
    }

    fn open(bytes: &[u8]) -> Xlsx<Cursor<Vec<u8>>> {
        Xlsx::new(Cursor::new(bytes.to_vec())).unwrap()
    }

    fn read(rows: Vec<Row>) -> Range<Data> {
        open(&render_rows(rows)).worksheet_range("Báo cáo").unwrap()
    }

    fn dec(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn header_row_holds_the_titles_even_without_rows() {
        let range = read(Vec::new());
        let titles: Vec<String> = range
            .rows()
            .next()
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            titles,
            [
                "Tên hàng",
                "Số lượng",
                "Giá trị",
                "Ngày",
                "Thời điểm",
                "Hạn dùng"
            ]
        );
        assert_eq!(range.height(), 1);
    }

    #[test]
    fn text_that_looks_like_a_formula_stays_text() {
        let risky = [
            "=1+1",
            "=HYPERLINK(\"http://evil\",\"x\")",
            "+84901234567",
            "-5",
            "@SUM(A1)",
            "{=1+1}",
            "http://evil.example",
            "00123",
            "Nước hoa hồng <b> & \"x\"",
        ];
        let bytes = render_rows(risky.iter().map(|t| row(t)).collect());
        let mut book = open(&bytes);
        let range = book.worksheet_range("Báo cáo").unwrap();
        for (i, text) in (1u32..).zip(risky) {
            assert_eq!(
                range.get_value((i, 0)),
                Some(&Data::String(text.to_owned())),
                "{text}"
            );
        }
        let formulas = book.worksheet_formula("Báo cáo").unwrap();
        assert_eq!(formulas.used_cells().count(), 0);
    }

    #[test]
    fn numbers_are_numbers_and_keep_their_digits() {
        let values = [
            "0",
            "0.1",
            "-12.345",
            "1250000",
            "9999999999999.99",
            "123456789.012345",
            "8.1",
            "1.10",
        ];
        let rows = values
            .iter()
            .map(|v| Row {
                number: Some(dec(v)),
                ..row("x")
            })
            .collect();
        let range = read(rows);
        for (i, v) in (1u32..).zip(values) {
            let expected = Data::Float(v.parse().unwrap());
            assert_eq!(range.get_value((i, 1)), Some(&expected), "{v}");
            assert_eq!(range.get_value((i, 2)), Some(&expected), "{v}");
        }
    }

    #[test]
    fn number_formats_follow_the_value() {
        let formats = Formats::new();
        let same = |a: &Format, pattern: &str| *a == Format::new().set_num_format(pattern);
        assert!(same(formats.number(dec("5.000")), "#,##0"));
        assert!(same(formats.number(dec("5.250")), "#,##0.00"));
        assert!(same(formats.money(dec("5.5")), "#,##0.00"));
        assert!(same(formats.money(dec("5.1234")), "#,##0.0000"));
        assert!(same(formats.money(dec("5")), "#,##0"));
    }

    #[test]
    fn dates_are_real_dates_in_vietnam_time() {
        let range = read(vec![Row {
            day: NaiveDate::from_ymd_opt(2026, 12, 17),
            at: Utc.with_ymd_and_hms(2026, 12, 31, 18, 30, 5).single(),
            ..row("x")
        }]);
        let at = |col: u32| match range.get_value((1, col)) {
            Some(Data::DateTime(d)) => d.as_datetime().unwrap().to_string(),
            other => panic!("cột {col} phải là ngày: {other:?}"),
        };
        assert_eq!(at(3), "2026-12-17 00:00:00");
        assert_eq!(at(4), "2027-01-01 01:30:05");
        assert_eq!(at(5), "2026-12-01 00:00:00");
    }

    #[test]
    fn missing_values_are_blank_and_old_dates_become_text() {
        let range = read(vec![
            Row {
                text: None,
                ..row("")
            },
            Row {
                day: NaiveDate::from_ymd_opt(1800, 2, 3),
                ..row("x")
            },
        ]);
        for col in 0..6 {
            assert!(
                matches!(range.get_value((1, col)), None | Some(Data::Empty)),
                "{col}"
            );
        }
        assert_eq!(
            range.get_value((2, 3)),
            Some(&Data::String("03/02/1800".into()))
        );
    }

    #[test]
    fn very_long_text_is_cut_to_what_a_cell_can_hold() {
        let range = read(vec![row(&"😀".repeat(20_000))]);
        let Some(Data::String(text)) = range.get_value((1, 0)) else {
            panic!("phải là chữ");
        };
        assert!(text.ends_with('…') && text.encode_utf16().count() <= MAX_CELL_UNITS);
    }

    #[test]
    fn one_file_can_hold_several_sheets() {
        let bytes = render(vec![
            Sheet::new("Chi tiết", columns(), vec![row("a")]),
            Sheet::new("Tổng hợp", columns(), vec![row("b"), row("c")]),
        ])
        .unwrap();
        let mut book = open(&bytes);
        assert_eq!(book.sheet_names(), ["Chi tiết", "Tổng hợp"]);
        assert_eq!(book.worksheet_range("Tổng hợp").unwrap().height(), 3);
    }
}
