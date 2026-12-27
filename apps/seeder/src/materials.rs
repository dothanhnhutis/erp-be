use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use application::media::{clean_file_name, coa, document_file_name};
use calamine::{Data, Reader, Xlsx, open_workbook};
use chrono::{Datelike, NaiveDate};
use domain::{
    entities::{
        item::ItemType,
        stock::{DatePrecision, PartialDate},
    },
    repositories::stock::{NewCoaFile, NewVendorLot, VendorLotRepo, VendorLotWrite},
    storage::ObjectStorage,
};
use infrastructure::{
    postgres::tx::begin_as, repositories::stock::vendor_lot::PgVendorLotRepo,
    storage::s3::S3Storage,
};
use rust_decimal::Decimal;
use serde::Deserialize;
use sqlx::{AssertSqlSafe, PgPool};
use uuid::Uuid;

const MANIFEST: &str = "manifest.json";
const REPORT: &str = "bao-cao-seed.csv";
pub(crate) const ROW_KEY: &str = "#row";

const KEEP_TABLES: [&str; 18] = [
    "_sqlx_migrations",
    "audit_excluded_tables",
    "files",
    "locations",
    "notification_preferences",
    "operation_mode_changes",
    "password_tokens",
    "permissions",
    "role_grantable_roles",
    "role_permissions",
    "roles",
    "storage_bins",
    "uoms",
    "user_avatars",
    "user_roles",
    "user_sessions",
    "users",
    "warehouse_zones",
];

pub async fn purge(pool: &PgPool, storage: &S3Storage) -> Result<()> {
    let public: Vec<String> = sqlx::query_scalar(
        "SELECT f.path FROM files f WHERE EXISTS (SELECT 1 FROM item_images i WHERE i.file_id = f.id)",
    )
    .fetch_all(pool)
    .await?;
    let private: Vec<String> = sqlx::query_scalar(
        "SELECT f.path FROM files f \
         WHERE NOT EXISTS (SELECT 1 FROM item_images i WHERE i.file_id = f.id) \
           AND NOT EXISTS (SELECT 1 FROM user_avatars a WHERE a.file_id = f.id)",
    )
    .fetch_all(pool)
    .await?;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = current_schema() AND c.relkind IN ('r', 'p') \
           AND NOT c.relispartition AND c.relname <> ALL($1) ORDER BY 1",
    )
    .bind(&KEEP_TABLES[..])
    .fetch_all(pool)
    .await?;

    let mut tx = begin_as(pool, "SYSTEM").await?;
    let list = tables
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(", ");
    sqlx::query(AssertSqlSafe(format!("TRUNCATE {list}")))
        .execute(&mut *tx)
        .await
        .context("TRUNCATE thất bại")?;
    sqlx::query(
        "DELETE FROM files f WHERE NOT EXISTS (SELECT 1 FROM user_avatars a WHERE a.file_id = f.id)",
    )
    .execute(&mut *tx)
    .await?;
    let uoms = sqlx::query("DELETE FROM uoms WHERE NOT is_system")
        .execute(&mut *tx)
        .await?
        .rows_affected();
    sqlx::query("TRUNCATE audit_logs").execute(&mut *tx).await?;
    tx.commit().await?;
    tracing::info!(
        tables = tables.len(),
        uoms,
        "purge: đã xoá dữ liệu nghiệp vụ"
    );

    storage
        .delete_public(&public)
        .await
        .context("không xoá được file public cũ")?;
    storage
        .delete_private(&private)
        .await
        .context("không xoá được file private cũ")?;
    tracing::info!(
        public = public.len(),
        private = private.len(),
        "purge: đã xoá file cũ trên storage"
    );
    Ok(())
}

#[derive(Deserialize)]
struct Manifest {
    raw_materials: Vec<ManifestItem>,
}

#[derive(Deserialize)]
struct ManifestItem {
    code: String,
    coas: Vec<ManifestCoa>,
}

#[derive(Deserialize)]
struct ManifestCoa {
    lot_no: String,
    manufacture_date: Option<String>,
    expiration_date: Option<String>,
    file: String,
}

pub(crate) type Row = HashMap<String, String>;

#[derive(Clone)]
struct Candidate {
    lot: String,
    mfg: Option<String>,
    expiry: Option<String>,
    file: Option<String>,
    from_sheet: bool,
    info: LotInfo,
}

impl Candidate {
    fn describe(&self) -> String {
        format!(
            "{} — NSX {}, HSD {}{}",
            if self.from_sheet {
                "sheet vendor_lots"
            } else {
                "manifest"
            },
            self.mfg.as_deref().unwrap_or("-"),
            self.expiry.as_deref().unwrap_or("-"),
            self.file
                .as_deref()
                .map(|f| format!(", file {f}"))
                .unwrap_or_default()
        )
    }
}

#[derive(Clone, Default)]
struct LotInfo {
    vendor: Option<String>,
    coa_name: Option<String>,
    manufacturer: Option<String>,
    origin: Option<String>,
    notes: Option<String>,
}

#[derive(Default)]
pub(crate) struct Report {
    lines: Vec<(String, String, String)>,
}

impl Report {
    pub(crate) fn add(&mut self, kind: &str, code: &str, detail: impl Into<String>) {
        self.lines
            .push((kind.to_owned(), code.to_owned(), detail.into()));
    }

    fn write(&self, path: &Path) -> Result<()> {
        let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let mut out = String::from("\u{feff}Loại,Mã,Chi tiết\n");
        for (kind, code, detail) in &self.lines {
            let _ = writeln!(out, "{},{},{}", quote(kind), quote(code), quote(detail));
        }
        std::fs::write(path, out).with_context(|| format!("không ghi được {}", path.display()))
    }
}

#[derive(Default)]
struct Counts {
    items: u64,
    vendors: u64,
    vendor_items: u64,
    lots: u64,
    lots_existing: u64,
    coas: u64,
}

pub async fn import(
    pool: &PgPool,
    storage: &S3Storage,
    dir: &Path,
    workbook_name: &str,
    uploader: Option<&str>,
) -> Result<()> {
    let uploader = uploader_id(pool, uploader).await?;
    let mut workbook: Xlsx<_> = open_workbook(dir.join(workbook_name))
        .with_context(|| format!("không mở được {}", dir.join(workbook_name).display()))?;
    let items = sheet_rows(&mut workbook, "items")?;
    let suppliers = sheet_rows(&mut workbook, "vendors")?;
    let providers = sheet_rows(&mut workbook, "vendor_items")?;
    let coa_rows = sheet_rows(&mut workbook, "vendor_lots")?;
    let manifest: Manifest = serde_json::from_slice(
        &std::fs::read(dir.join(MANIFEST))
            .with_context(|| format!("không đọc được {}", dir.join(MANIFEST).display()))?,
    )
    .context("manifest.json sai định dạng")?;

    let mut report = Report::default();
    let mut counts = Counts::default();
    let actor = uploader.to_string();

    if !uom_ids(pool).await?.contains_key("KG") {
        bail!("chưa có đơn vị KG — chạy `erp-seeder system` trước");
    }
    let new_uoms = crate::units::import_uoms(pool, &mut workbook, &actor, &mut report).await?;
    let uoms = uom_ids(pool).await?;

    let mut tx = begin_as(pool, &actor).await?;
    let mut item_ids: HashMap<String, Uuid> = HashMap::new();
    for row in &items {
        let (Some(code), Some(name)) = (field(row, "code"), field(row, "name")) else {
            report.add(
                "Bỏ hàng hoá",
                field(row, "code").unwrap_or("-"),
                format!("{}: thiếu code hoặc name", row_ref(row)),
            );
            continue;
        };
        let item = match item_input(row, &uoms) {
            Ok(item) => item,
            Err(why) => {
                report.add("Bỏ hàng hoá", code, format!("{}: {why}", row_ref(row)));
                continue;
            }
        };
        let inserted = sqlx::query(
            "INSERT INTO items (code, name, alias, item_type, base_uom_id, is_stock_tracked, \
             is_lot_managed, requires_qc, shelf_life_months, expiry_warning_days, \
             min_stock_qty_base, reorder_qty_base, is_active) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
             ON CONFLICT ON CONSTRAINT uq_items_code DO NOTHING",
        )
        .bind(code)
        .bind(name)
        .bind(field(row, "alias"))
        .bind(item.item_type.as_str())
        .bind(item.base_uom)
        .bind(item.tracked)
        .bind(item.lot_managed)
        .bind(item.qc)
        .bind(item.shelf_life_months)
        .bind(item.expiry_warning_days)
        .bind(item.min_stock)
        .bind(item.reorder)
        .bind(item.active)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("thêm hàng hoá {code}"))?
        .rows_affected();
        counts.items += inserted;
        let id: Uuid = sqlx::query_scalar("SELECT id FROM items WHERE code = $1")
            .bind(code)
            .fetch_one(&mut *tx)
            .await?;
        item_ids.insert(code.to_owned(), id);
    }

    let mut vendor_ids: HashMap<String, Uuid> = HashMap::new();
    for row in &suppliers {
        let (Some(code), Some(name)) = (field(row, "code"), field(row, "name")) else {
            report.add(
                "Bỏ NCC",
                field(row, "code").unwrap_or("-"),
                format!("{}: thiếu code hoặc name", row_ref(row)),
            );
            continue;
        };
        let active = match crate::units::flag(row, "is_active") {
            Ok(v) => v.unwrap_or(true),
            Err(why) => {
                report.add("Bỏ NCC", code, format!("{}: {why}", row_ref(row)));
                continue;
            }
        };
        let inserted = sqlx::query(
            "INSERT INTO vendors (code, name, alias, tax_code, address, phone, email, notes, \
             is_active) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT ON CONSTRAINT uq_vendors_code DO NOTHING",
        )
        .bind(code)
        .bind(name)
        .bind(field(row, "alias"))
        .bind(field(row, "tax_code"))
        .bind(field(row, "address"))
        .bind(field(row, "phone"))
        .bind(field(row, "email"))
        .bind(field(row, "notes"))
        .bind(active)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("thêm NCC {code}"))?
        .rows_affected();
        counts.vendors += inserted;
        let id: Uuid = sqlx::query_scalar("SELECT id FROM vendors WHERE code = $1")
            .bind(code)
            .fetch_one(&mut *tx)
            .await?;
        vendor_ids.insert(code.to_owned(), id);
    }

    let mut item_vendors: HashMap<String, Vec<Uuid>> = HashMap::new();
    for row in &providers {
        let (Some(vendor), Some(item)) = (field(row, "vendor_code"), field(row, "item_code"))
        else {
            continue;
        };
        let (Some(&vendor_id), Some(&item_id)) = (vendor_ids.get(vendor), item_ids.get(item))
        else {
            let missing = match (vendor_ids.contains_key(vendor), item_ids.contains_key(item)) {
                (false, false) => format!("không có NCC {vendor} và hàng {item}"),
                (false, true) => format!("không có NCC {vendor} trong sheet vendors"),
                _ => format!("không có hàng {item} trong sheet items"),
            };
            report.add(
                "Bỏ liên kết NCC – hàng",
                &format!("{vendor} / {item}"),
                missing,
            );
            continue;
        };
        let vendors = item_vendors.entry(item.to_owned()).or_default();
        if vendors.contains(&vendor_id) {
            continue;
        }
        vendors.push(vendor_id);
        counts.vendor_items += sqlx::query(
            "INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(vendor_id)
        .bind(item_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    }
    tx.commit().await?;
    tracing::info!(
        items = counts.items,
        vendors = counts.vendors,
        vendor_items = counts.vendor_items,
        "import: đã thêm hàng hoá, NCC"
    );
    let conversions = crate::units::import_conversions(
        pool,
        &mut workbook,
        &actor,
        &item_ids,
        &uoms,
        &mut report,
    )
    .await?;

    let mut origins: HashMap<String, LotInfo> = HashMap::new();
    let mut groups: BTreeMap<(String, String), Vec<Candidate>> = BTreeMap::new();
    for row in &coa_rows {
        let (Some(code), Some(lot)) = (field(row, "item_code"), field(row, "vendor_lot_code"))
        else {
            report.add(
                "Bỏ COA",
                field(row, "item_code").unwrap_or("-"),
                format!("{}: thiếu item_code hoặc vendor_lot_code", row_ref(row)),
            );
            continue;
        };
        if !item_ids.contains_key(code) {
            report.add(
                "Bỏ COA",
                code,
                format!("lô {lot}: không có hàng trong sheet items"),
            );
            continue;
        }
        let text = |key: &str| field(row, key).map(str::to_owned);
        let info = LotInfo {
            vendor: text("vendor_code"),
            coa_name: text("coa_name"),
            manufacturer: text("manufacturer"),
            origin: text("origin"),
            notes: text("notes"),
        };
        origins.entry(code.to_owned()).or_insert_with(|| LotInfo {
            vendor: None,
            notes: None,
            ..info.clone()
        });
        groups
            .entry((code.to_owned(), lot.to_owned()))
            .or_default()
            .push(Candidate {
                lot: lot.to_owned(),
                mfg: text("mfg_date"),
                expiry: text("expiry_date"),
                file: None,
                from_sheet: true,
                info,
            });
    }
    for item in &manifest.raw_materials {
        if !item_ids.contains_key(&item.code) {
            report.add(
                "Bỏ COA",
                &item.code,
                format!(
                    "{} COA trong manifest: không có hàng trong sheet items",
                    item.coas.len()
                ),
            );
            continue;
        }
        for c in &item.coas {
            let lot = c.lot_no.trim();
            if lot.is_empty() {
                report.add(
                    "Bỏ COA",
                    &item.code,
                    format!("file {}: thiếu số lô", c.file),
                );
                continue;
            }
            groups
                .entry((item.code.clone(), lot.to_owned()))
                .or_default()
                .push(Candidate {
                    lot: lot.to_owned(),
                    mfg: non_empty(c.manufacture_date.as_deref()),
                    expiry: non_empty(c.expiration_date.as_deref()),
                    file: Some(c.file.clone()),
                    from_sheet: false,
                    info: LotInfo::default(),
                });
        }
    }

    let repo = PgVendorLotRepo::new(pool.clone());
    let chosen_lots: Vec<(String, Candidate)> = groups
        .into_iter()
        .flat_map(|((code, _), candidates)| {
            split(&code, candidates, &mut report)
                .into_iter()
                .map(move |c| (code.clone(), c))
                .collect::<Vec<_>>()
        })
        .collect();
    let total = chosen_lots.len();
    for (n, (code, chosen)) in chosen_lots.into_iter().enumerate() {
        let item_id = item_ids[&code];
        let info = if chosen.from_sheet {
            chosen.info.clone()
        } else {
            origins.get(&code).cloned().unwrap_or_default()
        };
        let vendor_id = match info.vendor.as_deref() {
            Some(vendor) => match vendor_ids.get(vendor) {
                Some(id) => Some(*id),
                None => {
                    report.add(
                        "Bỏ COA",
                        &code,
                        format!(
                            "lô {}: không có NCC {vendor} trong sheet vendors",
                            chosen.lot
                        ),
                    );
                    continue;
                }
            },
            None => match item_vendors.get(&code).map(Vec::as_slice) {
                Some([only]) => Some(*only),
                _ => None,
            },
        };
        let (mfg, expiry) = lot_dates(&code, &chosen, &mut report);

        let existing: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
            "SELECT id, coa_file_id FROM vendor_lots \
             WHERE item_id = $1 AND vendor_id IS NOT DISTINCT FROM $2 AND vendor_lot_code = $3 \
               AND mfg_date IS NOT DISTINCT FROM $4 AND expiry_date IS NOT DISTINCT FROM $5",
        )
        .bind(item_id)
        .bind(vendor_id)
        .bind(&chosen.lot)
        .bind(mfg.map(|d| d.date()))
        .bind(expiry.map(|d| d.date()))
        .fetch_optional(pool)
        .await?;
        let (lot_id, has_coa) = match existing {
            Some((id, coa)) => {
                counts.lots_existing += 1;
                (id, coa.is_some())
            }
            None => {
                let created = repo
                    .create(
                        NewVendorLot {
                            item_id,
                            vendor_id,
                            vendor_lot_code: chosen.lot.clone(),
                            coa_name: info.coa_name.clone(),
                            manufacturer: info.manufacturer.clone(),
                            origin: info.origin.clone(),
                            mfg,
                            expiry,
                            notes: info.notes.clone(),
                        },
                        &actor,
                    )
                    .await
                    .map_err(|e| anyhow::anyhow!("tạo lô {code}/{}: {e:?}", chosen.lot))?;
                match created {
                    VendorLotWrite::Done(record) => {
                        counts.lots += 1;
                        (record.id, false)
                    }
                    other => {
                        report.add("Lỗi tạo lô", &code, format!("lô {}: {other:?}", chosen.lot));
                        continue;
                    }
                }
            }
        };

        if let Some(file) = chosen.file.as_deref()
            && !has_coa
        {
            match attach(
                &repo,
                storage,
                dir,
                uploader,
                lot_id,
                &code,
                &chosen.lot,
                file,
            )
            .await
            {
                Ok(()) => counts.coas += 1,
                Err(e) => report.add("Lỗi gắn COA", &code, format!("lô {}: {e:#}", chosen.lot)),
            }
        }
        if (n + 1) % 100 == 0 {
            tracing::info!("import: {}/{total} lô", n + 1);
        }
    }

    let boms =
        crate::bom_stock::import_boms(pool, &mut workbook, uploader, &uoms, &mut report).await?;
    let stock =
        crate::bom_stock::import_stock(pool, &mut workbook, uploader, &uoms, &mut report).await?;

    let report_path = dir.join(REPORT);
    report.write(&report_path)?;
    tracing::info!(
        items = counts.items,
        vendors = counts.vendors,
        vendor_items = counts.vendor_items,
        uoms = new_uoms,
        conversions,
        lots = counts.lots,
        lots_existing = counts.lots_existing,
        coas = counts.coas,
        boms,
        stock_lines = stock,
        report_lines = report.lines.len(),
        report = %report_path.display(),
        "import: hoàn tất"
    );
    Ok(())
}

type DateKey = (Option<NaiveDate>, Option<NaiveDate>);

fn date_key(c: &Candidate) -> Option<DateKey> {
    let parse = |v: Option<&str>| match v {
        None => Some(None),
        Some(v) => parse_date(v).map(|d| Some(d.date())),
    };
    let mfg = parse(c.mfg.as_deref())?;
    let expiry = parse(c.expiry.as_deref())?;
    if let (Some(m), Some(e)) = (mfg, expiry)
        && e <= m
    {
        return None;
    }
    Some((mfg, expiry))
}

fn split(code: &str, candidates: Vec<Candidate>, report: &mut Report) -> Vec<Candidate> {
    let mut clusters: Vec<(DateKey, Vec<Candidate>)> = Vec::new();
    let mut invalid = Vec::new();
    for c in candidates {
        match date_key(&c) {
            Some(key) => match clusters.iter_mut().find(|(k, _)| *k == key) {
                Some((_, list)) => list.push(c),
                None => clusters.push((key, vec![c])),
            },
            None => invalid.push(c),
        }
    }

    let mut out = Vec::new();
    for (_, mut list) in clusters {
        list.sort_by_key(|c| !c.from_sheet);
        let mut chosen = list.remove(0);
        if chosen.file.is_none() {
            chosen.file = list.iter().find_map(|c| c.file.clone());
        }
        for other in list
            .iter()
            .filter(|c| c.from_sheet || c.file != chosen.file)
        {
            report.add(
                "Trùng COA",
                code,
                format!(
                    "lô {}: cùng NSX, HSD; giữ {}; bỏ {}",
                    chosen.lot,
                    chosen.describe(),
                    other.describe()
                ),
            );
        }
        out.push(chosen);
    }

    if out.is_empty() {
        invalid.sort_by_key(|c| (!c.from_sheet, c.file.is_none()));
        let mut rest = invalid.into_iter();
        let Some(mut chosen) = rest.next() else {
            return out;
        };
        let rest: Vec<Candidate> = rest.collect();
        if chosen.file.is_none() {
            chosen.file = rest.iter().find_map(|c| c.file.clone());
        }
        for other in &rest {
            report.add(
                "Trùng số lô",
                code,
                format!(
                    "lô {}: các dòng đều sai ngày; giữ {}; bỏ {}",
                    chosen.lot,
                    chosen.describe(),
                    other.describe()
                ),
            );
        }
        out.push(chosen);
        return out;
    }

    for bad in invalid {
        if let [only] = out.as_mut_slice()
            && only.file.is_none()
            && bad.file.is_some()
        {
            only.file = bad.file.clone();
            report.add(
                "Ngày sai",
                code,
                format!(
                    "lô {}: bỏ dòng sai ngày ({}), gắn file của nó vào lô {}",
                    bad.lot,
                    bad.describe(),
                    only.describe()
                ),
            );
        } else {
            report.add(
                "Ngày sai",
                code,
                format!(
                    "lô {}: bỏ dòng sai ngày ({}), đã có lô cùng số với ngày hợp lệ",
                    bad.lot,
                    bad.describe()
                ),
            );
        }
    }
    out
}

fn lot_dates(
    code: &str,
    lot: &Candidate,
    report: &mut Report,
) -> (Option<PartialDate>, Option<PartialDate>) {
    let parse = |label: &str, value: Option<&str>, report: &mut Report| {
        let value = value?;
        let parsed = parse_date(value);
        if parsed.is_none() {
            report.add(
                "Ngày sai",
                code,
                format!(
                    "lô {}: {label} \"{value}\" không đọc được, để trống",
                    lot.lot
                ),
            );
        }
        parsed
    };
    let mfg = parse("NSX", lot.mfg.as_deref(), report);
    let expiry = parse("HSD", lot.expiry.as_deref(), report);
    if let (Some(m), Some(e)) = (mfg, expiry)
        && e.date() <= m.date()
    {
        report.add(
            "Ngày sai",
            code,
            format!(
                "lô {}: HSD {} không sau NSX {}, để trống cả hai",
                lot.lot,
                lot.expiry.as_deref().unwrap_or_default(),
                lot.mfg.as_deref().unwrap_or_default()
            ),
        );
        return (None, None);
    }
    (mfg, expiry)
}

pub(crate) fn parse_date(value: &str) -> Option<PartialDate> {
    let parts: Vec<&str> = value.trim().split('/').collect();
    let num = |s: &str| s.trim().parse::<u32>().ok();
    match parts.as_slice() {
        [d, m, y] => NaiveDate::from_ymd_opt(num(y)? as i32, num(m)?, num(d)?)
            .and_then(|date| PartialDate::new(date, DatePrecision::Day).ok()),
        [m, y] => NaiveDate::from_ymd_opt(num(y)? as i32, num(m)?, 1)
            .and_then(|date| PartialDate::new(date, DatePrecision::Month).ok()),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
async fn attach(
    repo: &PgVendorLotRepo,
    storage: &S3Storage,
    dir: &Path,
    uploader: Uuid,
    lot_id: Uuid,
    code: &str,
    lot: &str,
    file: &str,
) -> Result<()> {
    let path: PathBuf = dir.join(file);
    let bytes = std::fs::read(&path).with_context(|| format!("đọc {}", path.display()))?;
    if bytes.len() > coa::MAX_COA_BYTES {
        bail!("file {file} quá 20 MB");
    }
    let (kind, bytes) = tokio::task::spawn_blocking(move || coa::process(bytes))
        .await?
        .map_err(|e| anyhow::anyhow!("file {file} không hợp lệ: {e:?}"))?;
    let file_id = Uuid::now_v7();
    let destination = format!("vendor-lots/{lot_id}/coa");
    let file_name = format!("{file_id}.{}", kind.extension());
    let key = format!("{destination}/{file_name}");
    let size = bytes.len() as i64;
    storage
        .put_private(&key, bytes, kind.mime_type())
        .await
        .with_context(|| format!("tải {file} lên storage"))?;
    let original_name = document_file_name(
        &clean_file_name(Some(format!("COA {code} {lot}")), "coa"),
        kind.extension(),
    );
    let attached = repo
        .attach_coa(
            lot_id,
            NewCoaFile {
                file_id,
                destination,
                file_name,
                original_name,
                mime_type: kind.mime_type(),
                size,
            },
            uploader,
        )
        .await;
    match attached {
        Ok(VendorLotWrite::Done(_)) => Ok(()),
        other => {
            let _ = storage.delete_private(&[key]).await;
            bail!("không gắn được COA: {other:?}")
        }
    }
}

pub(crate) async fn uploader_id(pool: &PgPool, email: Option<&str>) -> Result<Uuid> {
    let id: Option<Uuid> = match email {
        Some(email) => {
            sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = lower($1)")
                .bind(email)
                .fetch_optional(pool)
                .await?
        }
        None => {
            sqlx::query_scalar("SELECT id FROM users ORDER BY created_at LIMIT 1")
                .fetch_optional(pool)
                .await?
        }
    };
    id.context("không tìm thấy người dùng để ghi là người tải COA (--uploader <email>)")
}

pub(crate) fn sheet_rows<R: std::io::Read + std::io::Seek>(
    workbook: &mut Xlsx<R>,
    name: &str,
) -> Result<Vec<Row>> {
    let range = workbook
        .worksheet_range(name)
        .with_context(|| format!("không đọc được sheet {name}"))?;
    let mut rows = range.rows();
    let header: Vec<Option<String>> = rows
        .next()
        .with_context(|| format!("sheet {name} trống"))?
        .iter()
        .map(cell_text)
        .collect();
    Ok(rows
        .enumerate()
        .map(|(i, cells)| {
            let row = header
                .iter()
                .zip(cells)
                .filter_map(|(h, c)| Some((h.clone()?, cell_text(c)?)))
                .collect::<Row>();
            (i + 2, row)
        })
        .filter(|(_, row)| !row.is_empty())
        .map(|(n, mut row)| {
            row.insert(ROW_KEY.to_owned(), n.to_string());
            row
        })
        .collect())
}

fn cell_text(cell: &Data) -> Option<String> {
    let text = match cell {
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) if f.fract() == 0.0 => format!("{f:.0}"),
        Data::Float(f) => f.to_string(),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(d) => {
            let date = d.as_datetime()?.date();
            format!("{:02}/{:02}/{}", date.day(), date.month(), date.year())
        }
        Data::Error(_) | Data::Empty => return None,
    };
    non_empty(Some(&text))
}

pub(crate) fn field<'a>(row: &'a Row, key: &str) -> Option<&'a str> {
    row.get(key).map(String::as_str)
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
}

pub(crate) async fn uom_ids(pool: &PgPool) -> Result<HashMap<String, Uuid>> {
    Ok(
        sqlx::query_as::<_, (String, Uuid)>("SELECT code, id FROM uoms WHERE is_active")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect(),
    )
}

fn item_type(value: Option<&str>) -> Option<ItemType> {
    let Some(value) = value else {
        return Some(ItemType::RawMaterial);
    };
    match value.to_lowercase().as_str() {
        "nguyên liệu" | "raw_material" => Some(ItemType::RawMaterial),
        "bao bì" | "packaging" => Some(ItemType::Packaging),
        "bán thành phẩm" | "semi_finished" => Some(ItemType::SemiFinished),
        "thành phẩm" | "finished_good" => Some(ItemType::FinishedGood),
        "dung môi" | "solvent" => Some(ItemType::Solvent),
        _ => None,
    }
}

struct ItemInput {
    item_type: ItemType,
    base_uom: Uuid,
    tracked: bool,
    lot_managed: bool,
    qc: bool,
    shelf_life_months: Option<i32>,
    expiry_warning_days: Option<i32>,
    min_stock: Option<Decimal>,
    reorder: Option<Decimal>,
    active: bool,
}

fn item_input(row: &Row, uoms: &HashMap<String, Uuid>) -> Result<ItemInput, String> {
    use crate::units::{flag, positive_decimal, whole_number};
    let item_type = item_type(field(row, "item_type")).ok_or_else(|| {
        format!(
            "item_type \"{}\" phải là RAW_MATERIAL, PACKAGING, SEMI_FINISHED, FINISHED_GOOD \
             hoặc SOLVENT",
            field(row, "item_type").unwrap_or_default()
        )
    })?;
    let unit = field(row, "base_uom_code").unwrap_or("KG").to_uppercase();
    let base_uom = *uoms
        .get(&unit)
        .ok_or_else(|| format!("không có đơn vị {unit}"))?;
    let tracked = flag(row, "is_stock_tracked")?.unwrap_or(true);
    let lot_managed = flag(row, "is_lot_managed")?.unwrap_or(tracked);
    let qc = flag(row, "requires_qc")?.unwrap_or(tracked);
    let shelf_life_months = whole_number(row, "shelf_life_months", 1, 600)?;
    let expiry_warning_days = whole_number(row, "expiry_warning_days", 1, 3650)?;
    let min_stock = positive_decimal(row, "min_stock_qty_base")?;
    let reorder = positive_decimal(row, "reorder_qty_base")?;
    if !tracked {
        if lot_managed || qc {
            return Err(
                "is_stock_tracked = FALSE thì is_lot_managed và requires_qc phải là FALSE".into(),
            );
        }
        if shelf_life_months.is_some()
            || expiry_warning_days.is_some()
            || min_stock.is_some()
            || reorder.is_some()
        {
            return Err("is_stock_tracked = FALSE thì không ghi shelf_life_months, \
                 expiry_warning_days, min_stock_qty_base, reorder_qty_base"
                .into());
        }
    }
    Ok(ItemInput {
        item_type,
        base_uom,
        tracked,
        lot_managed,
        qc,
        shelf_life_months,
        expiry_warning_days,
        min_stock,
        reorder,
        active: flag(row, "is_active")?.unwrap_or(true),
    })
}

pub(crate) fn row_ref(row: &Row) -> String {
    format!("dòng {}", field(row, ROW_KEY).unwrap_or("?"))
}
