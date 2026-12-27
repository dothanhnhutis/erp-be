use std::{
    collections::HashSet,
    fs::File,
    io::{self, Seek, Write},
};

use chrono::{FixedOffset, Utc};
use domain::{
    entities::{
        dossier::{Dossier, DossierFile, DossierInvoice, DossierMaterial},
        production::ProductionOrderRecord,
    },
    permissions::{GoodsReceiptView, ProductionOrderView, StockView, VendorInvoiceView},
    repositories::dossier::DossierRepo,
    storage::ObjectStorage,
};
use tokio::{sync::Semaphore, task::spawn_blocking};
use uuid::Uuid;
use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

use super::order::ORDER_NOT_FOUND;
use crate::{
    authz::{Actor, Granted},
    dto::dossier::DossierResponse,
    errors::AppError,
};

pub const ZIP_MIME: &str = "application/zip";
pub const MAX_DOSSIER_BYTES: u64 = 500 * 1024 * 1024;
pub const DOSSIER_EMPTY: &str =
    "Chưa có COA, giấy đánh giá lại hay hoá đơn nào cho các nguyên vật liệu đã dùng của mẻ này";
pub const DOSSIER_TOO_LARGE: &str =
    "Hồ sơ mẻ vượt quá 500 MB, hãy tải riêng từng mẻ bán thành phẩm";
pub const DOSSIER_TOO_DEEP: &str = "Mẻ dùng quá nhiều mẻ bán thành phẩm lồng nhau, không gom được \
     đủ hồ sơ; hãy mở hồ sơ của từng mẻ bán thành phẩm";

const COA_FOLDER: &str = "COA";
const REEVALUATION_FOLDER: &str = "Danh-gia-lai";
const INVOICE_FOLDER: &str = "Hoa-don";
const UNKNOWN_VENDOR: &str = "NCC";
const UNKNOWN_NUMBER: &str = "khong-so";
const MAX_NAME_CHARS: usize = 60;
const MAX_CONCURRENT_BUILDS: usize = 2;
const BUILD_FAILED: &str = "không tạo được hồ sơ mẻ";

static SLOTS: Semaphore = Semaphore::const_new(MAX_CONCURRENT_BUILDS);

pub type ViewGrant = (Granted<ProductionOrderView>, Granted<StockView>);
pub type DownloadGrant = (
    Granted<ProductionOrderView>,
    Granted<StockView>,
    Granted<GoodsReceiptView>,
    Granted<VendorInvoiceView>,
);

#[derive(Debug)]
pub struct DossierZip {
    pub file_name: String,
    pub file: File,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    path: String,
    file: DossierFile,
}

pub struct DossierService<R, O> {
    repo: R,
    storage: O,
}

impl<R: DossierRepo, O: ObjectStorage> DossierService<R, O> {
    pub fn new(repo: R, storage: O) -> Self {
        Self { repo, storage }
    }

    pub async fn get(&self, _granted: ViewGrant, id: Uuid) -> Result<DossierResponse, AppError> {
        let dossier = self.load(id).await?;
        let entries = entries(&dossier);
        let order = root_order(&dossier)?.clone();
        Ok(DossierResponse::new(
            order,
            dossier,
            entries.len(),
            total_bytes(&entries),
        ))
    }

    pub async fn download(
        &self,
        _granted: DownloadGrant,
        actor: &Actor,
        id: Uuid,
    ) -> Result<DossierZip, AppError> {
        let dossier = self.load(id).await?;
        let entries = entries(&dossier);
        if entries.is_empty() {
            return Err(AppError::Validation(DOSSIER_EMPTY.into()));
        }
        if total_bytes(&entries) > MAX_DOSSIER_BYTES {
            return Err(AppError::Validation(DOSSIER_TOO_LARGE.into()));
        }
        let file_name = format!(
            "ho-so-me_{}.zip",
            safe_name(&root_order(&dossier)?.batch_no, "me")
        );

        let _slot = SLOTS.acquire().await.map_err(build_failed)?;
        let file_count = entries.len();
        let (file, size_bytes) = self.build(entries).await?;
        tracing::info!(
            actor = %actor.audit_id(),
            order_id = %id,
            file_count,
            size_bytes,
            "đã tạo hồ sơ mẻ để tải về"
        );
        Ok(DossierZip {
            file_name,
            file,
            size_bytes,
        })
    }

    async fn load(&self, id: Uuid) -> Result<Dossier, AppError> {
        let dossier = self
            .repo
            .find(id)
            .await?
            .ok_or_else(|| AppError::NotFound(ORDER_NOT_FOUND.into()))?;
        if dossier.truncated {
            return Err(AppError::Validation(DOSSIER_TOO_DEEP.into()));
        }
        Ok(dossier)
    }

    async fn build(&self, entries: Vec<Entry>) -> Result<(File, u64), AppError> {
        let modified = zip_time();
        let mut zip = blocking(|| tempfile::tempfile().map(ZipWriter::new)).await?;
        let mut read_bytes = 0;
        for Entry { path, file } in entries {
            let bytes = self.storage.get_private(&file.key).await.map_err(|e| {
                tracing::error!(file_id = %file.id, "không đọc được file của hồ sơ mẻ: {e}");
                unreadable_file(&file)
            })?;
            read_bytes += bytes.len() as u64;
            if read_bytes > MAX_DOSSIER_BYTES {
                return Err(AppError::Validation(DOSSIER_TOO_LARGE.into()));
            }
            let options = SimpleFileOptions::default()
                .compression_method(compression(&file.mime_type))
                .last_modified_time(modified);
            zip = blocking(move || {
                zip.start_file(path, options)?;
                zip.write_all(&bytes)?;
                Ok(zip)
            })
            .await?;
        }
        blocking(move || {
            let mut file = zip.finish()?;
            let size_bytes = file.stream_position()?.max(file.metadata()?.len());
            file.rewind()?;
            Ok((file, size_bytes))
        })
        .await
    }
}

fn unreadable_file(file: &DossierFile) -> AppError {
    AppError::Conflict(format!(
        "Không đọc được file \"{}\" nên chưa tạo hồ sơ. Hãy thử lại; nếu vẫn lỗi thì tải lại \
         file này lên",
        file.original_name
    ))
}

fn build_failed(e: impl std::fmt::Display) -> AppError {
    AppError::Internal(format!("{BUILD_FAILED}: {e}"))
}

async fn blocking<T, F>(work: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce() -> io::Result<T> + Send + 'static,
{
    spawn_blocking(work)
        .await
        .map_err(build_failed)?
        .map_err(build_failed)
}

fn root_order(dossier: &Dossier) -> Result<&ProductionOrderRecord, AppError> {
    dossier
        .batches
        .first()
        .map(|b| &b.order)
        .ok_or_else(|| build_failed("hồ sơ không có mẻ nào"))
}

fn total_bytes(entries: &[Entry]) -> u64 {
    entries.iter().map(|e| e.file.size_bytes).sum()
}

fn compression(mime_type: &str) -> CompressionMethod {
    match mime_type {
        "application/pdf" | "image/jpeg" | "image/png" | "image/webp" => CompressionMethod::Stored,
        _ => CompressionMethod::Deflated,
    }
}

fn zip_time() -> DateTime {
    FixedOffset::east_opt(7 * 3600)
        .map(|vn| Utc::now().with_timezone(&vn).naive_local())
        .and_then(|now| {
            use chrono::{Datelike, Timelike};
            DateTime::from_date_and_time(
                u16::try_from(now.year()).ok()?,
                u8::try_from(now.month()).ok()?,
                u8::try_from(now.day()).ok()?,
                u8::try_from(now.hour()).ok()?,
                u8::try_from(now.minute()).ok()?,
                u8::try_from(now.second()).ok()?,
            )
            .ok()
        })
        .unwrap_or_default()
}

fn entries(dossier: &Dossier) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut taken = HashSet::new();
    for (index, batch) in dossier.batches.iter().enumerate() {
        let folder = format!(
            "{:02}_{}_{}",
            index + 1,
            safe_name(&batch.order.batch_no, "me"),
            safe_name(&batch.order.item.code, "hang"),
        );
        let mut seen = HashSet::new();
        for (kind, stem, file) in batch.materials.iter().flat_map(material_files) {
            if !seen.insert(file.id) {
                continue;
            }
            let path = unique_path(
                &mut taken,
                &format!("{folder}/{kind}/{stem}"),
                &extension(file),
            );
            out.push(Entry {
                path,
                file: file.clone(),
            });
        }
    }
    out
}

fn material_files(
    m: &DossierMaterial,
) -> impl Iterator<Item = (&'static str, String, &DossierFile)> {
    let coa = m
        .coa
        .iter()
        .map(move |file| (COA_FOLDER, coa_stem(m), file));
    let reevaluations = m.reevaluations.iter().map(move |r| {
        (
            REEVALUATION_FOLDER,
            format!("{}_{}", coa_stem(m), r.tested_on),
            &r.file,
        )
    });
    let invoices = m.invoices.iter().flat_map(move |invoice| {
        invoice
            .files
            .iter()
            .map(move |file| (INVOICE_FOLDER, invoice_stem(m, invoice), file))
    });
    coa.chain(reevaluations).chain(invoices)
}

fn coa_stem(m: &DossierMaterial) -> String {
    let lot = m
        .vendor_lot
        .as_ref()
        .map_or(m.lot_code.as_str(), |l| l.vendor_lot_code.as_str());
    format!(
        "{}_{}",
        safe_name(&m.item.code, "hang"),
        safe_name(lot, "lo")
    )
}

fn invoice_stem(m: &DossierMaterial, invoice: &DossierInvoice) -> String {
    format!(
        "{}_{}",
        safe_name(m.vendor_name.as_deref().unwrap_or_default(), UNKNOWN_VENDOR),
        safe_name(
            invoice.number.as_deref().unwrap_or_default(),
            UNKNOWN_NUMBER
        )
    )
}

fn unique_path(taken: &mut HashSet<String>, stem: &str, extension: &str) -> String {
    let mut path = format!("{stem}.{extension}");
    let mut copy = 2;
    while !taken.insert(path.to_lowercase()) {
        path = format!("{stem}_{copy}.{extension}");
        copy += 1;
    }
    path
}

fn extension(file: &DossierFile) -> String {
    match file.mime_type.as_str() {
        "application/pdf" => "pdf".into(),
        "image/jpeg" => "jpg".into(),
        "image/png" => "png".into(),
        "image/webp" => "webp".into(),
        "application/xml" | "text/xml" => "xml".into(),
        _ => file
            .original_name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .filter(|ext| {
                (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
            })
            .unwrap_or_else(|| "bin".into()),
    }
}

fn safe_name(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        match c {
            '\u{300}'..='\u{36f}' => {}
            '-' | '_' | '.' => out.push(c),
            c if c.is_alphanumeric() => out.push(without_accent(c)),
            _ if !out.ends_with('-') => out.push('-'),
            _ => {}
        }
    }
    let edge = |c: char| matches!(c, '-' | '_' | '.');
    let name: String = out
        .trim_matches(edge)
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim_end_matches(edge);
    if name.is_empty() { fallback } else { name }.to_owned()
}

fn without_accent(c: char) -> char {
    const GROUPS: [(char, &str); 7] = [
        ('a', "àáảãạăằắẳẵặâầấẩẫậ"),
        ('d', "đ"),
        ('e', "èéẻẽẹêềếểễệ"),
        ('i', "ìíỉĩị"),
        ('o', "òóỏõọôồốổỗộơờớởỡợ"),
        ('u', "ùúủũụưừứửữự"),
        ('y', "ỳýỷỹỵ"),
    ];
    if c.is_ascii() {
        return c;
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    match GROUPS.iter().find(|(_, group)| group.contains(lower)) {
        Some((plain, _)) if lower == c => *plain,
        Some((plain, _)) => plain.to_ascii_uppercase(),
        None => c,
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, io::Read, sync::Mutex, time::Duration};

    use chrono::{NaiveDate, Utc};
    use domain::{
        entities::{
            dossier::{
                DossierBatch, DossierGap, DossierInvoiceSource, DossierReceipt,
                DossierReevaluation, DossierVendorLot,
            },
            item::{ItemRef, ItemType},
            production::{BomRef, BomStatus, ProductionOrderStatus, ProductionType},
            purchase_order::UserRef,
        },
        repositories::RepoError,
        storage::{PresignedUrl, StorageError},
    };
    use rust_decimal::Decimal;

    use super::*;

    struct FakeRepo(Option<Dossier>);

    impl DossierRepo for FakeRepo {
        async fn find(&self, _: Uuid) -> Result<Option<Dossier>, RepoError> {
            Ok(self.0.clone())
        }
    }

    #[derive(Default)]
    struct FakeStorage {
        objects: HashMap<String, Vec<u8>>,
        read: Mutex<Vec<String>>,
    }

    impl ObjectStorage for FakeStorage {
        async fn put_public(
            &self,
            _: &str,
            _: Vec<u8>,
            _: &'static str,
            _: &'static str,
        ) -> Result<(), StorageError> {
            unreachable!()
        }
        async fn delete_public(&self, _: &[String]) -> Result<(), StorageError> {
            unreachable!()
        }
        async fn put_private(
            &self,
            _: &str,
            _: Vec<u8>,
            _: &'static str,
        ) -> Result<(), StorageError> {
            unreachable!()
        }
        async fn get_private(&self, key: &str) -> Result<Vec<u8>, StorageError> {
            self.read.lock().unwrap().push(key.to_owned());
            self.objects
                .get(key)
                .cloned()
                .ok_or_else(|| StorageError("không có file".into()))
        }
        async fn delete_private(&self, _: &[String]) -> Result<(), StorageError> {
            unreachable!()
        }
        async fn presign_private_get(
            &self,
            _: &str,
            _: Duration,
            _: &str,
            _: &str,
        ) -> Result<PresignedUrl, StorageError> {
            unreachable!()
        }
    }

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn file(n: u128, mime_type: &str, size_bytes: u64) -> DossierFile {
        DossierFile {
            id: id(n),
            key: format!("k/{n}"),
            original_name: format!("goc {n}.pdf"),
            mime_type: mime_type.into(),
            size_bytes,
        }
    }

    fn pdf(n: u128) -> DossierFile {
        file(n, "application/pdf", 8)
    }

    fn item(code: &str, item_type: ItemType) -> ItemRef {
        ItemRef {
            id: Uuid::now_v7(),
            code: code.into(),
            name: code.into(),
            item_type,
            base_uom_code: "KG".into(),
            is_active: true,
        }
    }

    fn order(n: u128, batch_no: &str, code: &str) -> ProductionOrderRecord {
        let user = UserRef {
            id: id(1),
            username: None,
            email: "a@test.vn".into(),
        };
        let day = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        ProductionOrderRecord {
            id: id(n),
            order_number: format!("MO-{n}"),
            production_type: ProductionType::Compounding,
            item: item(code, ItemType::SemiFinished),
            bom: BomRef {
                id: id(2),
                version: 1,
                status: BomStatus::Active,
            },
            batch_no: batch_no.into(),
            market_lot_code: None,
            planned_qty: Decimal::ONE,
            uom_id: id(3),
            uom_code: "KG".into(),
            uom_name: "Kilogram".into(),
            conversion_factor: Decimal::ONE,
            planned_qty_base: Decimal::ONE,
            planned_start: day,
            planned_end: day,
            status: ProductionOrderStatus::Completed,
            notes: None,
            used_expired_lots: Vec::new(),
            produced_qty_base: Some(Decimal::ONE),
            created_by: user,
            released_by: None,
            released_at: None,
            completed_by: None,
            completed_at: None,
            cancelled_by: None,
            cancelled_at: None,
            cancel_reason: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn material(
        code: &str,
        vendor_lot: &str,
        coa: Option<DossierFile>,
        invoices: Vec<DossierInvoice>,
    ) -> DossierMaterial {
        DossierMaterial {
            item: item(code, ItemType::RawMaterial),
            lot_id: Uuid::now_v7(),
            lot_code: format!("LOT-{code}"),
            vendor_lot: Some(DossierVendorLot {
                id: Uuid::now_v7(),
                vendor_lot_code: vendor_lot.into(),
            }),
            vendor_name: Some("Khang Ngọc".into()),
            receipt: Some(DossierReceipt {
                id: id(7),
                gr_number: "GR2612-0001".into(),
            }),
            qty_base: Decimal::ONE,
            produced_by_order_id: None,
            coa,
            reevaluations: Vec::new(),
            invoices,
        }
    }

    fn invoice(number: &str, files: Vec<DossierFile>) -> DossierInvoice {
        DossierInvoice {
            source: DossierInvoiceSource::VendorInvoice,
            id: Uuid::now_v7(),
            number: Some(number.into()),
            invoice_date: None,
            files,
        }
    }

    fn sample() -> Dossier {
        let mut semi = material("BTP", "", None, vec![]);
        semi.vendor_lot = None;
        semi.produced_by_order_id = Some(id(11));
        semi.reevaluations = vec![DossierReevaluation {
            tested_on: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            new_expiry_date: None,
            file: pdf(6),
        }];
        let shared = invoice("0012", vec![pdf(3), file(4, "application/xml", 8)]);
        Dossier {
            truncated: false,
            batches: vec![
                DossierBatch {
                    order: order(10, "TP-01/26", "SERUM"),
                    materials: vec![
                        semi,
                        material("CHAI", "L 1", None, vec![invoice("0012", vec![pdf(3)])]),
                    ],
                },
                DossierBatch {
                    order: order(11, "BTP-01", "BTP"),
                    materials: vec![
                        material("NIA", "P01/512:6", Some(pdf(1)), vec![shared.clone()]),
                        material("NIA", "P01 512?6", Some(pdf(2)), vec![shared]),
                        material(
                            "GLY",
                            "G1",
                            Some(pdf(1)),
                            vec![invoice("0012", vec![pdf(5)])],
                        ),
                    ],
                },
            ],
        }
    }

    fn storage(keys: impl IntoIterator<Item = u128>) -> FakeStorage {
        FakeStorage {
            objects: keys
                .into_iter()
                .map(|n| (format!("k/{n}"), format!("file {n:03}").into_bytes()))
                .collect(),
            read: Mutex::default(),
        }
    }

    fn view() -> ViewGrant {
        (
            Actor::System.require().unwrap(),
            Actor::System.require().unwrap(),
        )
    }

    fn all() -> DownloadGrant {
        (
            Actor::System.require().unwrap(),
            Actor::System.require().unwrap(),
            Actor::System.require().unwrap(),
            Actor::System.require().unwrap(),
        )
    }

    async fn download(
        dossier: Option<Dossier>,
        storage: FakeStorage,
    ) -> Result<DossierZip, AppError> {
        DossierService::new(FakeRepo(dossier), storage)
            .download(all(), &Actor::System, id(10))
            .await
    }

    #[tokio::test]
    async fn zip_is_grouped_by_batch_and_readable() {
        let zip = download(Some(sample()), storage(1..=6)).await.unwrap();
        assert_eq!(zip.file_name, "ho-so-me_TP-01-26.zip");
        assert_eq!(zip.file.metadata().unwrap().len(), zip.size_bytes);

        let mut archive = zip::ZipArchive::new(zip.file).unwrap();
        let mut found = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            found.push((entry.name().unwrap().into_owned(), text));
        }
        let expected = [
            (
                "01_TP-01-26_SERUM/Danh-gia-lai/BTP_LOT-BTP_2026-12-01.pdf",
                "file 006",
            ),
            ("01_TP-01-26_SERUM/Hoa-don/Khang-Ngoc_0012.pdf", "file 003"),
            ("02_BTP-01_BTP/COA/NIA_P01-512-6.pdf", "file 001"),
            ("02_BTP-01_BTP/Hoa-don/Khang-Ngoc_0012.pdf", "file 003"),
            ("02_BTP-01_BTP/Hoa-don/Khang-Ngoc_0012.xml", "file 004"),
            ("02_BTP-01_BTP/COA/NIA_P01-512-6_2.pdf", "file 002"),
            ("02_BTP-01_BTP/Hoa-don/Khang-Ngoc_0012_2.pdf", "file 005"),
        ];
        assert_eq!(
            found,
            expected.map(|(path, text)| (path.to_owned(), text.to_owned()))
        );
    }

    #[tokio::test]
    async fn overview_counts_what_the_zip_holds() {
        let res = DossierService::new(FakeRepo(Some(sample())), storage([]))
            .get(view(), id(10))
            .await
            .unwrap();
        assert_eq!(res.order.batch_no, "TP-01/26");
        assert_eq!((res.file_count, res.total_bytes), (7, 56));
        assert_eq!(res.missing_count, 1, "chỉ CHAI (nguyên liệu) thiếu COA");
        assert_eq!(res.batches.len(), 2);

        let mut bare = sample();
        bare.batches[1].materials[2]
            .invoices
            .push(invoice("13", vec![]));
        let res = DossierService::new(FakeRepo(Some(bare)), storage([]))
            .get(view(), id(10))
            .await
            .unwrap();
        let gly = &res.batches[1].materials[2];
        assert_eq!(gly.receipt.as_ref().unwrap().gr_number, "GR2612-0001");
        assert_eq!(gly.invoices.len(), 1, "chỉ liệt kê hoá đơn có file");
        assert_eq!(gly.missing, [DossierGap::Invoice]);
    }

    #[tokio::test]
    async fn unreadable_file_yields_no_zip() {
        let err = download(Some(sample()), storage([1, 2, 3, 5, 6]))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m.contains("goc 4.pdf")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn empty_too_large_too_deep_and_unknown_are_refused() {
        let mut empty = sample();
        for batch in &mut empty.batches {
            for m in &mut batch.materials {
                m.coa = None;
                m.reevaluations.clear();
                m.invoices.clear();
            }
        }
        let err = download(Some(empty), storage([])).await.unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == DOSSIER_EMPTY));

        let mut large = sample();
        large.batches[1].materials[0].coa = Some(file(1, "application/pdf", MAX_DOSSIER_BYTES));
        let repo = DossierService::new(FakeRepo(Some(large)), storage(1..=6));
        let err = repo
            .download(all(), &Actor::System, id(10))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == DOSSIER_TOO_LARGE));
        assert!(repo.storage.read.lock().unwrap().is_empty());

        let mut deep = sample();
        deep.truncated = true;
        let err = download(Some(deep), storage(1..=6)).await.unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == DOSSIER_TOO_DEEP));

        let err = download(None, storage([])).await.unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == ORDER_NOT_FOUND));
    }

    #[test]
    fn names_are_safe_everywhere() {
        assert_eq!(safe_name("Đại Dương Xanh", "x"), "Dai-Duong-Xanh");
        assert_eq!(
            safe_name("Nguye\u{302}\u{303}n Ba\u{301}", "x"),
            "Nguyen-Ba"
        );
        assert_eq!(safe_name("../../etc\\a:b*?\"<>|", "x"), "etc-a-b");
        assert_eq!(safe_name(" .. ", "NCC"), "NCC");
        assert_eq!(safe_name("株式会社", "x"), "株式会社");
        assert_eq!(safe_name(&"a".repeat(200), "x").len(), MAX_NAME_CHARS);

        let mut other = file(1, "application/msword", 1);
        other.original_name = "a.DOC".into();
        assert_eq!(extension(&other), "doc");
        other.original_name = "a.b/../c".into();
        assert_eq!(extension(&other), "bin");
    }
}
