use std::{
    collections::{BTreeMap, HashMap},
    str::FromStr,
};

use anyhow::{Result, anyhow};
use application::services::{production::bom::problem_message, stock::opening::rejection_reason};
use calamine::{Reader, Xlsx};
use chrono::{Local, NaiveDate};
use domain::{
    entities::{
        production::ProductionType,
        stock::{LotStatus, PartialDate},
    },
    repositories::{
        bom::{BomContent, BomRepo, BomWrite, NewBom, NewBomLine, NewBomPhase},
        stock::{NewVendorLot, VendorLotRepo, VendorLotWrite},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
    },
};
use infrastructure::repositories::{
    production::bom::PgBomRepo, stock::opening::PgStockOpeningRepo,
    stock::vendor_lot::PgVendorLotRepo,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use crate::materials::{Report, Row, field, parse_date, row_ref, sheet_rows};

const SEED_NOTE: &str = "Nạp từ sheet ERP";

struct Item {
    id: Uuid,
    item_type: String,
    base_uom: Uuid,
}

async fn items(pool: &PgPool) -> Result<HashMap<String, Item>> {
    Ok(sqlx::query_as::<_, (String, Uuid, String, Uuid)>(
        "SELECT code, id, item_type, base_uom_id FROM items",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(code, id, item_type, base_uom)| {
        (
            code,
            Item {
                id,
                item_type,
                base_uom,
            },
        )
    })
    .collect())
}

fn optional_sheet<R: std::io::Read + std::io::Seek>(
    workbook: &mut Xlsx<R>,
    name: &str,
) -> Result<Option<Vec<Row>>> {
    if workbook.sheet_names().iter().any(|n| n == name) {
        sheet_rows(workbook, name).map(Some)
    } else {
        Ok(None)
    }
}

fn decimal(value: &str) -> Option<Decimal> {
    Decimal::from_str(&value.replace(',', ".")).ok()
}

fn percent(row: &Row, key: &str, default: Decimal) -> Result<Decimal, String> {
    match field(row, key) {
        None => Ok(default),
        Some(v) => decimal(v)
            .map(|d| d / Decimal::ONE_HUNDRED)
            .ok_or_else(|| format!("{key} \"{v}\" không phải số")),
    }
}

fn unit_of(row: &Row, uoms: &HashMap<String, Uuid>) -> Result<Option<Uuid>, String> {
    match field(row, "unit") {
        None => Ok(None),
        Some(u) => uoms
            .get(&u.to_uppercase())
            .copied()
            .map(Some)
            .ok_or_else(|| format!("không có đơn vị {u}")),
    }
}

fn day(value: &str) -> Option<NaiveDate> {
    parse_date(value)
        .filter(|d| d.precision() == domain::entities::stock::DatePrecision::Day)
        .map(|d| d.date())
}

fn production_type(value: Option<&str>) -> Option<ProductionType> {
    match value?.to_lowercase().as_str() {
        "pha chế" | "compounding" => Some(ProductionType::Compounding),
        "đóng gói" | "packaging" => Some(ProductionType::Packaging),
        _ => None,
    }
}

fn lot_status(value: Option<&str>) -> Option<LotStatus> {
    let Some(value) = value else {
        return Some(LotStatus::Released);
    };
    match value.to_lowercase().as_str() {
        "đạt" | "released" => Some(LotStatus::Released),
        "chờ qc" | "quarantine" => Some(LotStatus::Quarantine),
        "không đạt" | "rejected" => Some(LotStatus::Rejected),
        _ => None,
    }
}

fn lot_code_ok(code: &str) -> bool {
    let mut chars = code.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
}

pub async fn import_boms<R: std::io::Read + std::io::Seek>(
    pool: &PgPool,
    workbook: &mut Xlsx<R>,
    creator: Uuid,
    uoms: &HashMap<String, Uuid>,
    report: &mut Report,
) -> Result<u64> {
    let (Some(headers), lines) = (
        optional_sheet(workbook, "bom")?,
        optional_sheet(workbook, "bom_line")?.unwrap_or_default(),
    ) else {
        return Ok(0);
    };
    let items = items(pool).await?;
    let mut by_code: HashMap<String, Vec<&Row>> = HashMap::new();
    for row in &lines {
        match field(row, "code") {
            Some(code) => by_code.entry(code.to_owned()).or_default().push(row),
            None => report.add(
                "Bỏ dòng BOM",
                "-",
                format!("{}: thiếu mã hàng", row_ref(row)),
            ),
        }
    }

    let repo = PgBomRepo::new(pool.clone());
    let actor = creator.to_string();
    let mut created = 0;
    for row in &headers {
        let Some(code) = field(row, "code") else {
            report.add("Bỏ BOM", "-", format!("{}: thiếu mã hàng", row_ref(row)));
            continue;
        };
        match bom_input(pool, row, code, &items, &by_code, uoms, creator).await? {
            Err(why) => report.add("Bỏ BOM", code, why),
            Ok(None) => {}
            Ok(Some(bom)) => {
                let written = repo
                    .create(bom, &actor)
                    .await
                    .map_err(|e| anyhow!("tạo BOM {code}: {e:?}"))?;
                match written {
                    BomWrite::Done(_) => created += 1,
                    BomWrite::Rejected(problems) => report.add(
                        "Bỏ BOM",
                        code,
                        problems
                            .iter()
                            .map(problem_message)
                            .collect::<Vec<_>>()
                            .join("; "),
                    ),
                    BomWrite::Cycle => report.add(
                        "Bỏ BOM",
                        code,
                        "thành phần dùng lại chính hàng ra (vòng lặp)",
                    ),
                    other => report.add("Bỏ BOM", code, format!("{other:?}")),
                }
            }
        }
    }
    for code in by_code.keys() {
        if !headers.iter().any(|r| field(r, "code") == Some(code)) {
            report.add("Bỏ dòng BOM", code, "không có dòng tương ứng ở sheet bom");
        }
    }
    tracing::info!(boms = created, "import: đã tạo BOM nháp");
    Ok(created)
}

async fn bom_input(
    pool: &PgPool,
    row: &Row,
    code: &str,
    items: &HashMap<String, Item>,
    by_code: &HashMap<String, Vec<&Row>>,
    uoms: &HashMap<String, Uuid>,
    creator: Uuid,
) -> Result<Result<Option<NewBom>, String>> {
    let Some(item) = items.get(code) else {
        return Ok(Err(format!("{}: không có hàng {code}", row_ref(row))));
    };
    let existing: Option<i32> =
        sqlx::query_scalar("SELECT max(version) FROM boms WHERE item_id = $1")
            .bind(item.id)
            .fetch_one(pool)
            .await?;
    if let Some(version) = existing {
        return Ok(Err(format!("đã có BOM (phiên bản {version}), bỏ qua")));
    }
    let Some(kind) = production_type(field(row, "production_type")) else {
        return Ok(Err(format!(
            "{}: production_type phải là Pha chế hoặc Đóng gói",
            row_ref(row)
        )));
    };
    let Some(output_qty) = field(row, "output_qty")
        .and_then(decimal)
        .filter(|d| *d > Decimal::ZERO)
    else {
        return Ok(Err(format!(
            "{}: output_qty phải là số lớn hơn 0",
            row_ref(row)
        )));
    };
    let uom_id = match unit_of(row, uoms) {
        Ok(u) => u,
        Err(e) => return Ok(Err(format!("{}: {e}", row_ref(row)))),
    };
    let yield_rate = match percent(row, "yield_pct", Decimal::ONE) {
        Ok(r) if r > Decimal::ZERO && r <= Decimal::ONE => r,
        Ok(_) => {
            return Ok(Err(format!(
                "{}: yield_pct phải từ trên 0 đến 100",
                row_ref(row)
            )));
        }
        Err(e) => return Ok(Err(format!("{}: {e}", row_ref(row)))),
    };
    let effective_from = match field(row, "effective_from") {
        None => Local::now().date_naive(),
        Some(v) => match day(v) {
            Some(d) => d,
            None => {
                return Ok(Err(format!(
                    "{}: effective_from \"{v}\" phải là dd/mm/yyyy",
                    row_ref(row)
                )));
            }
        },
    };

    let Some(rows) = by_code.get(code) else {
        return Ok(Err("chưa có dòng thành phần ở sheet bom_line".into()));
    };
    let mut phases: Vec<NewBomPhase> = Vec::new();
    let mut lines = Vec::new();
    let mut problems = Vec::new();
    for line in rows {
        let at = row_ref(line);
        let Some(component) = field(line, "material_code") else {
            problems.push(format!("bom_line {at}: thiếu material_code"));
            continue;
        };
        let Some(component) = items.get(component) else {
            problems.push(format!("bom_line {at}: không có hàng {component}"));
            continue;
        };
        let Some(qty) = field(line, "qty")
            .and_then(decimal)
            .filter(|d| *d > Decimal::ZERO)
        else {
            problems.push(format!("bom_line {at}: qty phải là số lớn hơn 0"));
            continue;
        };
        let uom_id = match unit_of(line, uoms) {
            Ok(u) => u,
            Err(e) => {
                problems.push(format!("bom_line {at}: {e}"));
                continue;
            }
        };
        let scrap_rate = match percent(line, "scrap_pct", Decimal::ZERO) {
            Ok(r) if r >= Decimal::ZERO && r < Decimal::ONE => r,
            Ok(_) => {
                problems.push(format!("bom_line {at}: scrap_pct phải từ 0 đến dưới 100"));
                continue;
            }
            Err(e) => {
                problems.push(format!("bom_line {at}: {e}"));
                continue;
            }
        };
        let phase_code = field(line, "phase").map(str::to_uppercase);
        if let Some(p) = &phase_code
            && !phases.iter().any(|x| &x.code == p)
        {
            phases.push(NewBomPhase { code: p.clone() });
        }
        lines.push(NewBomLine {
            phase_code,
            component_item_id: component.id,
            uom_id,
            qty,
            scrap_rate,
            notes: field(line, "note").map(|n| n.chars().take(500).collect()),
        });
    }
    if !problems.is_empty() {
        return Ok(Err(problems.join("; ")));
    }
    Ok(Ok(Some(NewBom {
        item_id: item.id,
        production_type: kind,
        output_qty,
        uom_id,
        yield_rate,
        effective_from,
        effective_to: None,
        notes: field(row, "note").map(str::to_owned),
        created_by: creator,
        content: BomContent {
            phases,
            lines,
            process_doc: None,
        },
    })))
}

struct StockLine {
    at: String,
    code: String,
    line: NewOpeningLine,
}

pub async fn import_stock<R: std::io::Read + std::io::Seek>(
    pool: &PgPool,
    workbook: &mut Xlsx<R>,
    user: Uuid,
    uoms: &HashMap<String, Uuid>,
    report: &mut Report,
) -> Result<u64> {
    let Some(rows) = optional_sheet(workbook, "stock")? else {
        return Ok(0);
    };
    let items = items(pool).await?;
    let lots = PgVendorLotRepo::new(pool.clone());
    let actor = user.to_string();

    let seeded: HashMap<NaiveDate, String> = sqlx::query_as(
        "SELECT DISTINCT ON (opening_date) opening_date, opening_number FROM stock_openings \
         WHERE notes = $1 AND status <> 'CANCELLED' ORDER BY opening_date, opening_number",
    )
    .bind(SEED_NOTE)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    let mut skipped: BTreeMap<NaiveDate, u64> = BTreeMap::new();
    let mut by_date: BTreeMap<NaiveDate, Vec<StockLine>> = BTreeMap::new();
    for row in &rows {
        let code = field(row, "code").unwrap_or("-");
        if let Some(date) = field(row, "opening_date").and_then(day)
            && seeded.contains_key(&date)
        {
            *skipped.entry(date).or_default() += 1;
            continue;
        }
        match stock_line(pool, &lots, &actor, row, &items, uoms, report).await? {
            Ok((date, line)) => by_date.entry(date).or_default().push(StockLine {
                at: row_ref(row),
                code: code.to_owned(),
                line,
            }),
            Err(why) => report.add("Bỏ tồn kho", code, format!("{}: {why}", row_ref(row))),
        }
    }

    for (date, rows) in skipped {
        report.add(
            "Bỏ tồn kho",
            &date.format("%d/%m/%Y").to_string(),
            format!(
                "đã có phiếu tồn đầu kỳ {} nạp từ sheet cho ngày này, bỏ {rows} dòng",
                seeded[&date]
            ),
        );
    }

    let repo = PgStockOpeningRepo::new(pool.clone());
    let mut posted = 0;
    for (date, mut pending) in by_date {
        let label = date.format("%d/%m/%Y").to_string();
        let opening = loop {
            if pending.is_empty() {
                break None;
            }
            let written = repo
                .create(
                    NewStockOpening {
                        opening_date: date,
                        notes: Some(SEED_NOTE.to_owned()),
                        created_by: user,
                        lines: pending.iter().map(|p| p.line.clone()).collect(),
                    },
                    &actor,
                )
                .await
                .map_err(|e| anyhow!("tạo phiếu tồn đầu kỳ {label}: {e:?}"))?;
            match written {
                OpeningWrite::Done(detail) => break Some(detail),
                OpeningWrite::LinesRejected(rejected) => {
                    let mut drop: Vec<usize> = rejected
                        .iter()
                        .map(|(no, r)| {
                            let i = (*no - 1) as usize;
                            report.add(
                                "Bỏ tồn kho",
                                &pending[i].code,
                                format!("{}: {}", pending[i].at, rejection_reason(*r)),
                            );
                            i
                        })
                        .collect();
                    drop.sort_unstable();
                    drop.dedup();
                    for i in drop.into_iter().rev() {
                        pending.remove(i);
                    }
                }
                other => {
                    report.add("Lỗi tồn kho", &label, format!("{other:?}"));
                    break None;
                }
            }
        };
        let Some(detail) = opening else {
            continue;
        };
        let number = detail.opening.opening_number.clone();
        let written = repo
            .post(detail.opening.id, user, &actor)
            .await
            .map_err(|e| anyhow!("ghi sổ phiếu {number}: {e:?}"))?;
        match written {
            OpeningWrite::Done(_) => {
                posted += pending.len() as u64;
                tracing::info!(phieu = %number, lines = pending.len(), "import: đã ghi sổ tồn đầu kỳ");
            }
            OpeningWrite::LinesRejected(rejected) => {
                for (no, r) in rejected {
                    let p = &pending[(no - 1) as usize];
                    report.add(
                        "Tồn kho chưa ghi sổ",
                        &p.code,
                        format!(
                            "{}: {} — phiếu {number} để nháp, sửa trên web rồi ghi sổ",
                            p.at,
                            rejection_reason(r)
                        ),
                    );
                }
            }
            other => report.add(
                "Tồn kho chưa ghi sổ",
                &label,
                format!("phiếu {number} để nháp: {other:?}"),
            ),
        }
    }
    Ok(posted)
}

async fn stock_line(
    pool: &PgPool,
    lots: &PgVendorLotRepo,
    actor: &str,
    row: &Row,
    items: &HashMap<String, Item>,
    uoms: &HashMap<String, Uuid>,
    report: &mut Report,
) -> Result<Result<(NaiveDate, NewOpeningLine), String>> {
    let Some(date) = field(row, "opening_date") else {
        return Ok(Err("thiếu opening_date".into()));
    };
    let Some(date) = day(date) else {
        return Ok(Err(format!("opening_date \"{date}\" phải là dd/mm/yyyy")));
    };
    let Some(code) = field(row, "code") else {
        return Ok(Err("thiếu mã hàng".into()));
    };
    let Some(item) = items.get(code) else {
        return Ok(Err(format!("không có hàng {code}")));
    };
    let Some(qty) = field(row, "qty")
        .and_then(decimal)
        .filter(|d| *d > Decimal::ZERO)
    else {
        return Ok(Err("qty phải là số lớn hơn 0".into()));
    };
    let uom_id = match unit_of(row, uoms) {
        Ok(u) => u.unwrap_or(item.base_uom),
        Err(e) => return Ok(Err(e)),
    };
    let unit_cost_vnd = match field(row, "unit_price") {
        None => {
            report.add(
                "Tồn kho chưa có giá",
                code,
                format!("{}: để giá vốn 0", row_ref(row)),
            );
            Decimal::ZERO
        }
        Some(v) => match decimal(v).filter(|d| *d >= Decimal::ZERO) {
            Some(d) => d,
            None => return Ok(Err(format!("unit_price \"{v}\" phải là số không âm"))),
        },
    };
    let Some(status) = lot_status(field(row, "status")) else {
        return Ok(Err(format!(
            "status \"{}\" phải là Đạt, Chờ QC hoặc Không đạt",
            field(row, "status").unwrap_or_default()
        )));
    };
    let package_count = match field(row, "package_count") {
        None => None,
        Some(v) => match v.parse::<i32>() {
            Ok(n) if n > 0 => Some(n),
            _ => {
                return Ok(Err(format!(
                    "package_count \"{v}\" phải là số nguyên dương"
                )));
            }
        },
    };
    let (Some(location), Some(bin)) = (field(row, "location"), field(row, "bin")) else {
        return Ok(Err("thiếu location hoặc bin".into()));
    };
    let bins: Vec<Uuid> = sqlx::query_scalar(
        "SELECT b.id FROM storage_bins b JOIN warehouse_zones z ON z.id = b.zone_id \
         JOIN locations l ON l.id = z.location_id \
         WHERE upper(l.code) = upper($1) AND upper(b.code) = upper($2) AND z.zone_type = $3",
    )
    .bind(location)
    .bind(bin)
    .bind(&item.item_type)
    .fetch_all(pool)
    .await?;
    let storage_bin_id = match bins.as_slice() {
        [only] => *only,
        [] => {
            return Ok(Err(format!(
                "kho {location} không có vị trí {bin} trong khu vực dành cho loại hàng này"
            )));
        }
        _ => return Ok(Err(format!("kho {location} có nhiều vị trí tên {bin}"))),
    };

    let vendor_lot_lookup = !matches!(item.item_type.as_str(), "SEMI_FINISHED" | "FINISHED_GOOD");
    let mut lot_code = field(row, "internal_lot").map(str::to_uppercase);
    let mut vendor_lot_id = None;
    if let Some(lot_no) = field(row, "lot_no") {
        if vendor_lot_lookup {
            let (mfg, expiry) = match lot_row_dates(row) {
                Ok(d) => d,
                Err(e) => return Ok(Err(e)),
            };
            let wanted = LotRef {
                code,
                lot_no,
                supplier: field(row, "supplier"),
                mfg,
                expiry,
            };
            match vendor_lot(pool, lots, actor, item.id, &wanted, report).await? {
                Ok(id) => vendor_lot_id = Some(id),
                Err(e) => return Ok(Err(e)),
            }
        } else if lot_code.is_none() {
            lot_code = Some(lot_no.to_uppercase());
        }
    }
    if let Some(c) = &lot_code
        && !lot_code_ok(c)
    {
        return Ok(Err(format!(
            "mã lô nội bộ \"{c}\" chỉ được gồm chữ, số và . _ / -"
        )));
    }
    Ok(Ok((
        date,
        NewOpeningLine {
            item_id: item.id,
            storage_bin_id,
            uom_id,
            qty,
            lot_code,
            vendor_lot_id,
            lot_status: status,
            unit_cost_vnd,
            package_count,
            notes: field(row, "note").map(str::to_owned),
        },
    )))
}

struct LotRef<'a> {
    code: &'a str,
    lot_no: &'a str,
    supplier: Option<&'a str>,
    mfg: Option<PartialDate>,
    expiry: Option<PartialDate>,
}

fn lot_row_dates(row: &Row) -> Result<(Option<PartialDate>, Option<PartialDate>), String> {
    let parse = |key: &str| match field(row, key) {
        None => Ok(None),
        Some(v) => parse_date(v)
            .map(Some)
            .ok_or_else(|| format!("{key} \"{v}\" phải là dd/mm/yyyy hoặc mm/yyyy")),
    };
    let mfg = parse("mfg_date")?;
    let expiry = parse("expiry_date")?;
    if let (Some(m), Some(e)) = (mfg, expiry)
        && e.date() <= m.date()
    {
        return Err("expiry_date phải sau mfg_date".into());
    }
    Ok((mfg, expiry))
}

async fn vendor_lot(
    pool: &PgPool,
    lots: &PgVendorLotRepo,
    actor: &str,
    item_id: Uuid,
    wanted: &LotRef<'_>,
    report: &mut Report,
) -> Result<Result<Uuid, String>> {
    let LotRef {
        code,
        lot_no,
        supplier,
        mfg,
        expiry,
    } = *wanted;
    let vendor_id = match supplier {
        None => None,
        Some(s) => {
            let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM vendors WHERE code = $1")
                .bind(s)
                .fetch_optional(pool)
                .await?;
            match id {
                Some(id) => Some(id),
                None => return Ok(Err(format!("không có NCC {s}"))),
            }
        }
    };
    let found: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM vendor_lots WHERE item_id = $1 AND vendor_lot_code = $2 \
         AND ($3::uuid IS NULL OR vendor_id = $3) \
         AND ($4::date IS NULL OR mfg_date = $4) AND ($5::date IS NULL OR expiry_date = $5)",
    )
    .bind(item_id)
    .bind(lot_no)
    .bind(vendor_id)
    .bind(mfg.map(|d| d.date()))
    .bind(expiry.map(|d| d.date()))
    .fetch_all(pool)
    .await?;
    match found.as_slice() {
        [only] => return Ok(Ok(*only)),
        [] => {}
        _ => {
            return Ok(Err(format!(
                "lô NCC {lot_no} có nhiều lô (khác NCC hoặc khác ngày), ghi thêm supplier, \
                 mfg_date hoặc expiry_date"
            )));
        }
    }
    let vendor_id = match vendor_id {
        Some(id) => Some(id),
        None => {
            let vendors: Vec<Uuid> =
                sqlx::query_scalar("SELECT vendor_id FROM vendor_items WHERE item_id = $1")
                    .bind(item_id)
                    .fetch_all(pool)
                    .await?;
            match vendors.as_slice() {
                [only] => Some(*only),
                _ => None,
            }
        }
    };
    let created = lots
        .create(
            NewVendorLot {
                item_id,
                vendor_id,
                vendor_lot_code: lot_no.to_owned(),
                coa_name: None,
                manufacturer: None,
                origin: None,
                mfg,
                expiry,
                notes: None,
            },
            actor,
        )
        .await
        .map_err(|e| anyhow!("tạo lô NCC {code}/{lot_no}: {e:?}"))?;
    match created {
        VendorLotWrite::Done(record) => {
            report.add(
                "Tạo lô NCC mới",
                code,
                format!("lô {lot_no} chưa có trong sheet coa, tạo mới không có COA"),
            );
            Ok(Ok(record.id))
        }
        other => Ok(Err(format!("không tạo được lô NCC {lot_no}: {other:?}"))),
    }
}
