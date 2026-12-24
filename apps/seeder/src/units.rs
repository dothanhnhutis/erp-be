use std::{collections::HashMap, str::FromStr};

use anyhow::{Result, anyhow};
use calamine::{Reader, Xlsx};
use domain::{
    entities::item::{ConversionRejection, UomDimension},
    repositories::item::{ConversionWrite, ItemRepo, NewUom, UomRepo},
};
use infrastructure::repositories::catalog::{item::PgItemRepo, uom::PgUomRepo};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use crate::materials::{Report, Row, field, row_ref, sheet_rows};

pub(crate) fn optional_sheet<R: std::io::Read + std::io::Seek>(
    workbook: &mut Xlsx<R>,
    name: &str,
) -> Result<Option<Vec<Row>>> {
    if workbook.sheet_names().iter().any(|n| n == name) {
        sheet_rows(workbook, name).map(Some)
    } else {
        Ok(None)
    }
}

pub(crate) fn decimal(value: &str) -> Option<Decimal> {
    Decimal::from_str(&value.replace(',', ".")).ok()
}

pub(crate) fn flag(row: &Row, key: &str) -> Result<Option<bool>, String> {
    let Some(value) = field(row, key) else {
        return Ok(None);
    };
    match value.to_lowercase().as_str() {
        "true" | "1" | "có" | "x" => Ok(Some(true)),
        "false" | "0" | "không" => Ok(Some(false)),
        _ => Err(format!("{key} \"{value}\" phải là TRUE hoặc FALSE")),
    }
}

pub(crate) fn positive_decimal(row: &Row, key: &str) -> Result<Option<Decimal>, String> {
    match field(row, key) {
        None => Ok(None),
        Some(v) => decimal(v)
            .filter(|d| *d > Decimal::ZERO)
            .map(Some)
            .ok_or_else(|| format!("{key} \"{v}\" phải là số lớn hơn 0")),
    }
}

pub(crate) fn whole_number(
    row: &Row,
    key: &str,
    min: i32,
    max: i32,
) -> Result<Option<i32>, String> {
    match field(row, key) {
        None => Ok(None),
        Some(v) => v
            .parse::<i32>()
            .ok()
            .filter(|n| (min..=max).contains(n))
            .map(Some)
            .ok_or_else(|| format!("{key} \"{v}\" phải là số nguyên từ {min} đến {max}")),
    }
}

pub(crate) fn rate(row: &Row, key: &str, default: Decimal) -> Result<Decimal, String> {
    let Some(value) = field(row, key) else {
        return Ok(default);
    };
    let parsed = match value.strip_suffix('%') {
        Some(pct) => decimal(pct.trim()).map(|d| d / Decimal::ONE_HUNDRED),
        None => decimal(value),
    };
    parsed.ok_or_else(|| format!("{key} \"{value}\" không phải số"))
}

fn uom_code_ok(code: &str) -> bool {
    let mut chars = code.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && code
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

pub async fn import_uoms<R: std::io::Read + std::io::Seek>(
    pool: &PgPool,
    workbook: &mut Xlsx<R>,
    actor: &str,
    report: &mut Report,
) -> Result<u64> {
    let Some(rows) = optional_sheet(workbook, "uoms")? else {
        return Ok(0);
    };
    let repo = PgUomRepo::new(pool.clone());
    let mut created = 0;
    for row in &rows {
        let Some(code) = field(row, "code").map(str::to_uppercase) else {
            report.add("Bỏ đơn vị", "-", format!("{}: thiếu code", row_ref(row)));
            continue;
        };
        match uom_input(row, &code) {
            Err(why) => report.add("Bỏ đơn vị", &code, format!("{}: {why}", row_ref(row))),
            Ok(uom) => {
                let exists: Option<Uuid> =
                    sqlx::query_scalar("SELECT id FROM uoms WHERE code = $1")
                        .bind(&code)
                        .fetch_optional(pool)
                        .await?;
                if exists.is_some() {
                    continue;
                }
                repo.create(uom, actor)
                    .await
                    .map_err(|e| anyhow!("tạo đơn vị {code}: {e:?}"))?;
                created += 1;
            }
        }
    }
    tracing::info!(uoms = created, "import: đã thêm đơn vị tính");
    Ok(created)
}

fn uom_input(row: &Row, code: &str) -> Result<NewUom, String> {
    if code.chars().count() > 20 || !uom_code_ok(code) {
        return Err("code chỉ gồm chữ in hoa, số và . _ -, tối đa 20 ký tự".into());
    }
    let name = field(row, "name").ok_or("thiếu name")?;
    let dimension = field(row, "dimension")
        .map(str::to_uppercase)
        .and_then(|d| UomDimension::from_str(&d).ok())
        .ok_or("dimension phải là MASS, VOLUME, LENGTH, COUNT hoặc PACK")?;
    let ratio_to_anchor = positive_decimal(row, "ratio_to_anchor")?;
    match (dimension.has_ratio(), ratio_to_anchor) {
        (true, None) => return Err("dimension này phải ghi ratio_to_anchor".into()),
        (false, Some(_)) => return Err("dimension PACK không ghi ratio_to_anchor".into()),
        _ => {}
    }
    Ok(NewUom {
        code: code.to_owned(),
        name: name.chars().take(100).collect(),
        dimension,
        ratio_to_anchor,
    })
}

pub async fn import_conversions<R: std::io::Read + std::io::Seek>(
    pool: &PgPool,
    workbook: &mut Xlsx<R>,
    actor: &str,
    item_ids: &HashMap<String, Uuid>,
    uoms: &HashMap<String, Uuid>,
    report: &mut Report,
) -> Result<u64> {
    let Some(rows) = optional_sheet(workbook, "item_uom_conversions")? else {
        return Ok(0);
    };
    let repo = PgItemRepo::new(pool.clone());
    let mut written = 0;
    for row in &rows {
        let code = field(row, "item_code").unwrap_or("-");
        let at = row_ref(row);
        let Some(&item_id) = item_ids.get(code) else {
            report.add(
                "Bỏ quy đổi",
                code,
                format!("{at}: không có hàng trong sheet items"),
            );
            continue;
        };
        let Some(unit) = field(row, "uom_code").map(str::to_uppercase) else {
            report.add("Bỏ quy đổi", code, format!("{at}: thiếu uom_code"));
            continue;
        };
        let Some(&uom_id) = uoms.get(&unit) else {
            report.add(
                "Bỏ quy đổi",
                code,
                format!("{at}: không có đơn vị {unit} (khai báo ở sheet uoms)"),
            );
            continue;
        };
        let factor = match positive_decimal(row, "factor_to_base") {
            Ok(Some(f)) => f,
            Ok(None) => {
                report.add("Bỏ quy đổi", code, format!("{at}: thiếu factor_to_base"));
                continue;
            }
            Err(why) => {
                report.add("Bỏ quy đổi", code, format!("{at}: {why}"));
                continue;
            }
        };
        let result = repo
            .put_conversion(item_id, uom_id, factor, actor)
            .await
            .map_err(|e| anyhow!("quy đổi {code}/{unit}: {e:?}"))?;
        let why = match result {
            ConversionWrite::Done { .. } => {
                written += 1;
                continue;
            }
            ConversionWrite::ItemNotFound => "không có hàng".to_owned(),
            ConversionWrite::UomNotFound => format!("không có đơn vị {unit}"),
            ConversionWrite::UomInactive => format!("đơn vị {unit} đã ngừng dùng"),
            ConversionWrite::Rejected(ConversionRejection::SameAsBase) => {
                format!("{unit} là đơn vị gốc của hàng, không cần quy đổi")
            }
            ConversionWrite::Rejected(ConversionRejection::SameDimension) => format!(
                "{unit} cùng nhóm với đơn vị gốc, hệ thống đã tự quy đổi, không cần khai báo"
            ),
        };
        report.add("Bỏ quy đổi", code, format!("{at}: {why}"));
    }
    tracing::info!(conversions = written, "import: đã khai báo quy đổi đơn vị");
    Ok(written)
}
