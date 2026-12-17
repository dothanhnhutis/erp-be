use chrono::NaiveDate;
use domain::{
    entities::{
        inventory_period::PeriodMonth,
        material_receipt::{
            FirstQcResult, MaterialReceiptRow, SIGNER_COUNT, SIGNER_TITLES, SignerNames,
        },
        stock::{DatePrecision, PartialDate},
    },
    permissions::{GoodsReceiptPost, GoodsReceiptView},
    repositories::material_receipt::MaterialReceiptRepo,
};
use rust_decimal::Decimal;

use crate::{
    authz::{Actor, Granted},
    dto::material_receipt::{
        MaterialReceiptReportResponse, SaveSignersRequest, SignersResponse, signer_list,
    },
    errors::AppError,
    excel::{Column, Export, ExportFile, Sheet},
    word,
};

pub const SIGNERS_INCOMPLETE: &str = "Cần gửi đủ 4 tên người ký (để trống nếu chưa có)";
pub const SIGNER_TOO_LONG: &str = "Tên người ký tối đa 100 ký tự";

const FILE_NAME: &str = "bang-kiem-nhap-nguyen-lieu";
const MAX_ROWS: usize = 5000;
const SIGNER_MAX_CHARS: usize = 100;
const MARK: &str = "X";
const KEEP_WITH_NEXT: &str = "<w:keepNext/>";
const TEMPLATE: &[u8] = include_bytes!("../../../assets/material_receipt/template.docx");
const ROW: &str = include_str!("../../../assets/material_receipt/row.xml");

pub struct MaterialReceiptService<R: MaterialReceiptRepo> {
    repo: R,
}

impl<R: MaterialReceiptRepo> MaterialReceiptService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    async fn rows(&self, month: PeriodMonth) -> Result<Vec<MaterialReceiptRow>, AppError> {
        let rows = self.repo.rows(month, MAX_ROWS as u32 + 1).await?;
        if rows.len() > MAX_ROWS {
            return Err(AppError::Validation(format!(
                "Tháng {} có hơn {MAX_ROWS} dòng nhập nguyên liệu, vượt giới hạn của báo cáo",
                month.label()
            )));
        }
        Ok(rows)
    }

    async fn rows_to_print(&self, month: PeriodMonth) -> Result<Vec<MaterialReceiptRow>, AppError> {
        let rows = self.rows(month).await?;
        if rows.is_empty() {
            return Err(AppError::Validation(format!(
                "Tháng {} chưa có nguyên liệu nào được ghi sổ nhập kho nên không có gì để xuất",
                month.label()
            )));
        }
        Ok(rows)
    }

    pub async fn report(
        &self,
        _granted: Granted<GoodsReceiptView>,
        month: PeriodMonth,
    ) -> Result<MaterialReceiptReportResponse, AppError> {
        let rows = self.rows(month).await?;
        let signers = self.repo.signers().await?;
        Ok(MaterialReceiptReportResponse {
            month,
            rows: (1..).zip(rows).map(Into::into).collect(),
            signers: signer_list(signers.names),
        })
    }

    pub async fn docx(
        &self,
        _granted: Granted<GoodsReceiptView>,
        month: PeriodMonth,
    ) -> Result<ExportFile, AppError> {
        let rows = self.rows_to_print(month).await?;
        let names = self.repo.signers().await?.names;
        let bytes = tokio::task::spawn_blocking(move || document(month, &rows, &names))
            .await
            .map_err(|e| AppError::Internal(format!("tác vụ tạo file Word lỗi: {e}")))?
            .map_err(|e| AppError::Internal(format!("không tạo được file Word: {e}")))?;
        Ok(ExportFile {
            file_name: format!("{FILE_NAME}_{month}.docx"),
            bytes,
        })
    }

    pub async fn xlsx(
        &self,
        _granted: Granted<GoodsReceiptView>,
        month: PeriodMonth,
    ) -> Result<ExportFile, AppError> {
        let export = Export::begin(FILE_NAME).await?;
        let rows = (1..).zip(self.rows_to_print(month).await?).collect();
        let file = export
            .finish(vec![Sheet::new("Kiểm nhập nguyên liệu", columns(), rows)])
            .await?;
        Ok(ExportFile {
            file_name: format!("{FILE_NAME}_{month}.xlsx"),
            ..file
        })
    }

    pub async fn signers(
        &self,
        _granted: Granted<GoodsReceiptView>,
    ) -> Result<SignersResponse, AppError> {
        Ok(self.repo.signers().await?.into())
    }

    pub async fn save_signers(
        &self,
        _granted: Granted<GoodsReceiptPost>,
        actor: &Actor,
        req: SaveSignersRequest,
    ) -> Result<SignersResponse, AppError> {
        let names: Vec<String> = req
            .names
            .iter()
            .map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        if names.iter().any(|n| n.chars().count() > SIGNER_MAX_CHARS) {
            return Err(AppError::Validation(SIGNER_TOO_LONG.into()));
        }
        let names: SignerNames = names
            .try_into()
            .map_err(|_| AppError::Validation(SIGNERS_INCOMPLETE.into()))?;
        let saved = self
            .repo
            .save_signers(&names, actor.user_id(), &actor.audit_id())
            .await?;
        tracing::info!(actor = %actor.audit_id(), "đã đổi người ký bảng kiểm nhập nguyên liệu");
        Ok(saved.into())
    }
}

fn day(date: NaiveDate) -> String {
    date.format("%d/%m/%Y").to_string()
}

fn expiry(date: PartialDate) -> String {
    match date.precision() {
        DatePrecision::Day => day(date.date()),
        DatePrecision::Month => date.date().format("%m/%Y").to_string(),
    }
}

fn quantity(qty: Decimal) -> String {
    qty.normalize().to_string().replace('.', ",")
}

fn mark(row: &MaterialReceiptRow, result: FirstQcResult) -> &'static str {
    if row.qc_result == Some(result) {
        MARK
    } else {
        ""
    }
}

fn table_row(line_no: usize, row: &MaterialReceiptRow, last: bool) -> String {
    word::fill(ROW, |name| {
        let value = match name {
            "keep" => return if last { KEEP_WITH_NEXT } else { "" }.to_owned(),
            "line_no" => line_no.to_string(),
            "received_on" => day(row.received_on),
            "name" => row.name.clone(),
            "vendor" => row.vendor_name.clone(),
            "manufacturer" => row.manufacturer.clone().unwrap_or_default(),
            "uom" => row.uom_code.clone(),
            "lot" => row.vendor_lot_code.clone().unwrap_or_default(),
            "expiry" => row.expiry.map(expiry).unwrap_or_default(),
            "qty" => quantity(row.qty),
            "passed" => mark(row, FirstQcResult::Passed).to_owned(),
            "failed" => mark(row, FirstQcResult::Failed).to_owned(),
            _ => String::new(),
        };
        word::text(&value)
    })
}

fn signer_field<'a>(name: &str, prefix: &str, values: [&'a str; SIGNER_COUNT]) -> Option<&'a str> {
    let position: usize = name.strip_prefix(prefix)?.parse().ok()?;
    values.get(position.checked_sub(1)?).copied()
}

fn document(
    month: PeriodMonth,
    rows: &[MaterialReceiptRow],
    names: &SignerNames,
) -> zip::result::ZipResult<Vec<u8>> {
    let table: String = (1..)
        .zip(rows)
        .map(|(n, row)| table_row(n, row, n == rows.len()))
        .collect();
    word::render(TEMPLATE, |name| match name {
        "month" => month.label(),
        "rows" => table.clone(),
        _ => signer_field(name, "title_", SIGNER_TITLES)
            .or_else(|| signer_field(name, "name_", names.each_ref().map(String::as_str)))
            .map(word::text)
            .unwrap_or_default(),
    })
}

fn columns() -> Vec<Column<(usize, MaterialReceiptRow)>> {
    type Row = (usize, MaterialReceiptRow);
    vec![
        Column::number("STT", 6.0, |r: &Row| Decimal::from(r.0)),
        Column::date("Ngày", 12.0, |r: &Row| r.1.received_on),
        Column::text("Tên nguyên liệu", 36.0, |r: &Row| r.1.name.clone()),
        Column::text("Nhà cung cấp", 24.0, |r: &Row| r.1.vendor_name.clone()),
        Column::text("Tên nhà sản xuất", 36.0, |r: &Row| {
            r.1.manufacturer.clone()
        }),
        Column::text("Đơn vị tính", 10.0, |r: &Row| r.1.uom_code.clone()),
        Column::text("Số lô", 22.0, |r: &Row| r.1.vendor_lot_code.clone()),
        Column::partial_date("Hạn sử dụng", 12.0, |r: &Row| r.1.expiry),
        Column::number("Số lượng", 14.0, |r: &Row| r.1.qty),
        Column::text("Đạt", 8.0, |r: &Row| mark(&r.1, FirstQcResult::Passed)),
        Column::text("Không đạt", 10.0, |r: &Row| {
            mark(&r.1, FirstQcResult::Failed)
        }),
    ]
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Cursor, Read},
        sync::Mutex,
    };

    use domain::{
        entities::{item::ItemRef, item::ItemType, material_receipt::NameSource},
        entities::{material_receipt::ReportSigners, stock::PartialDate},
        repositories::RepoError,
    };
    use uuid::Uuid;
    use zip::ZipArchive;

    use super::*;

    #[derive(Default)]
    struct FakeRepo {
        rows: Vec<MaterialReceiptRow>,
        names: Mutex<SignerNames>,
    }

    impl MaterialReceiptRepo for FakeRepo {
        async fn rows(
            &self,
            _: PeriodMonth,
            limit: u32,
        ) -> Result<Vec<MaterialReceiptRow>, RepoError> {
            Ok(self.rows.iter().take(limit as usize).cloned().collect())
        }

        async fn signers(&self) -> Result<ReportSigners, RepoError> {
            Ok(ReportSigners {
                names: self.names.lock().unwrap().clone(),
                ..ReportSigners::default()
            })
        }

        async fn save_signers(
            &self,
            names: &SignerNames,
            _: Option<Uuid>,
            _: &str,
        ) -> Result<ReportSigners, RepoError> {
            *self.names.lock().unwrap() = names.clone();
            self.signers().await
        }
    }

    fn row(
        name: &str,
        expiry: Option<&str>,
        qc_result: Option<FirstQcResult>,
    ) -> MaterialReceiptRow {
        MaterialReceiptRow {
            receipt_id: Uuid::nil(),
            gr_number: "GR2611-0001".into(),
            received_on: NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
            name: name.into(),
            name_source: NameSource::Coa,
            item: ItemRef {
                id: Uuid::nil(),
                code: "NL1".into(),
                name: "Tên trong kho".into(),
                item_type: ItemType::RawMaterial,
                base_uom_code: "KG".into(),
                is_active: true,
            },
            lot: None,
            vendor_lot_id: None,
            vendor_name: "Jebsen & Jessen VN".into(),
            manufacturer: Some("Giga <Fine>".into()),
            uom_code: "KG".into(),
            vendor_lot_code: Some("13600429".into()),
            expiry: expiry.map(|d| PartialDate::parse(d).unwrap()),
            qty: "190.500".parse().unwrap(),
            qc_result,
        }
    }

    fn month() -> PeriodMonth {
        "2026-11".parse().unwrap()
    }

    fn granted<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn part(file: &[u8], name: &str) -> String {
        let mut text = String::new();
        ZipArchive::new(Cursor::new(file))
            .unwrap()
            .by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    }

    fn table(document: &str) -> Vec<Vec<String>> {
        let table = document.split("</w:tbl>").next().unwrap();
        table
            .split("<w:tr>")
            .skip(1)
            .map(|row| {
                row.split("<w:tc>")
                    .skip(1)
                    .map(|cell| {
                        cell.split("<w:t xml:space=\"preserve\">")
                            .skip(1)
                            .map(|t| t.split("</w:t>").next().unwrap())
                            .collect()
                    })
                    .collect()
            })
            .collect()
    }

    #[tokio::test]
    async fn word_file_follows_the_form() {
        let svc = MaterialReceiptService::new(FakeRepo {
            rows: vec![
                row(
                    "Ziga White {{qty}}",
                    Some("2028-04-28"),
                    Some(FirstQcResult::Passed),
                ),
                row("Allantoin", Some("2031-03"), Some(FirstQcResult::Failed)),
                row("Cồn", None, None),
            ],
            names: Mutex::new(["A".into(), "B & C".into(), String::new(), "D".into()]),
        });
        let file = svc.docx(granted(), month()).await.unwrap();
        assert_eq!(file.file_name, "bang-kiem-nhap-nguyen-lieu_2026-11.docx");
        let document = part(&file.bytes, "word/document.xml");
        assert!(document.contains("(THÁNG 11/2026)"));
        assert!(document.contains("B &amp; C") && document.contains("P.Chất lượng"));
        assert_eq!(document.matches("{{").count(), 1);

        let rows = table(&document);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0][1..3], ["Ngày", "Tên nguyên liệu"]);
        assert_eq!(
            rows[1],
            [
                "1",
                "02/11/2026",
                "Ziga White {{qty}}",
                "Jebsen &amp; Jessen VN",
                "Giga &lt;Fine&gt;",
                "KG",
                "13600429",
                "28/04/2028",
                "190,5",
                "X",
                ""
            ]
        );
        assert_eq!(rows[2][7..], ["03/2031", "190,5", "", "X"]);
        assert_eq!(rows[3][7..], ["", "190,5", "", ""]);

        assert_eq!(document.matches("<w:tblHeader/>").count(), 1);
        assert_eq!(document.matches("<w:cantSplit/>").count(), 7);
        let last = document.split("<w:tr>").nth(4).unwrap();
        assert!(last.contains(KEEP_WITH_NEXT));
        assert!(
            !document
                .split("<w:tr>")
                .nth(3)
                .unwrap()
                .contains(KEEP_WITH_NEXT)
        );

        let header = part(&file.bytes, "word/header2.xml");
        assert!(header.contains("SOP-08") && header.contains("BM.06"));
        assert!(!part(&file.bytes, "docProps/core.xml").contains("lastModifiedBy"));
    }

    #[tokio::test]
    async fn empty_month_shows_an_empty_table_but_prints_nothing() {
        let svc = MaterialReceiptService::new(FakeRepo::default());
        let report = svc.report(granted(), month()).await.unwrap();
        assert!(report.rows.is_empty());
        assert_eq!(report.signers.len(), 4);
        assert_eq!(report.signers[2].title, "P.Chất lượng");
        for result in [
            svc.docx(granted(), month()).await,
            svc.xlsx(granted(), month()).await,
        ] {
            let Err(AppError::Validation(m)) = result else {
                panic!("cần 422");
            };
            assert!(m.contains("11/2026"), "{m}");
        }
    }

    #[tokio::test]
    async fn too_many_rows_are_refused() {
        let svc = MaterialReceiptService::new(FakeRepo {
            rows: vec![row("A", None, None); MAX_ROWS + 1],
            ..FakeRepo::default()
        });
        assert!(matches!(
            svc.report(granted(), month()).await,
            Err(AppError::Validation(_))
        ));
    }

    #[tokio::test]
    async fn signer_names_are_checked_and_trimmed() {
        let svc = MaterialReceiptService::new(FakeRepo::default());
        let save = |names: Vec<String>| {
            svc.save_signers(granted(), &Actor::System, SaveSignersRequest { names })
        };
        assert!(matches!(
            save(vec!["A".into(); 3]).await,
            Err(AppError::Validation(m)) if m == SIGNERS_INCOMPLETE
        ));
        assert!(matches!(
            save(vec!["Đ".repeat(101); 4]).await,
            Err(AppError::Validation(m)) if m == SIGNER_TOO_LONG
        ));
        let saved = save(vec![
            "  Nguyễn   Văn A ".into(),
            String::new(),
            "Đ".repeat(100),
            " ".into(),
        ])
        .await
        .unwrap();
        assert_eq!(saved.signers[0].name, "Nguyễn Văn A");
        assert_eq!(saved.signers[3].name, "");
        assert_eq!(saved.signers[3].position, 4);
    }
}
