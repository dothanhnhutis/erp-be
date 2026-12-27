use chrono::{DateTime, Utc};
use domain::{
    entities::{
        audit_log::AuditAction,
        goods_receipt::{GoodsReceiptDetail, GrSourceType},
        material_receipt::{FirstQcResult, MaterialReceiptRow, NameSource, ReportSigners},
        stock::PartialDate,
    },
    repositories::{
        audit_log::{AuditLogFilter, AuditLogRepo},
        goods_receipt::{
            GoodsReceiptRepo, GrLineTarget, GrWrite, NewGoodsReceipt, NewGrLine,
            NewReceiptVendorLot, VendorLotInput,
        },
        material_receipt::MaterialReceiptRepo,
        stock::{LotRepo, VendorLotPatch, VendorLotRepo, VendorLotWrite},
    },
};
use infrastructure::{
    repositories::{
        audit_log::PgAuditLogRepo,
        stock::{
            lot::PgLotRepo, material_receipt::PgMaterialReceiptRepo, receipt::PgGoodsReceiptRepo,
            vendor_lot::PgVendorLotRepo,
        },
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

struct Fx {
    pool: PgPool,
    receipts: PgGoodsReceiptRepo,
    report: PgMaterialReceiptRepo,
    user: Uuid,
    vendor: Uuid,
    location: Uuid,
}

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn at(s: &str) -> DateTime<Utc> {
    s.parse().unwrap()
}

fn done(w: GrWrite<GoodsReceiptDetail>) -> GoodsReceiptDetail {
    match w {
        GrWrite::Done(d) => d,
        other => panic!("mong đợi Done, nhận {other:?}"),
    }
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let one = async |sql: &'static str| -> Uuid {
            sqlx::query_scalar(sql).fetch_one(&pool).await.unwrap()
        };
        let user = one(
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('kho@test.vn', 'kho', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let vendor = one("INSERT INTO vendors (code, name, alias) \
             VALUES ('V1', 'Công ty TNHH Khang Ngọc', 'Khang Ngọc') RETURNING id")
        .await;
        let location =
            one("INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id").await;
        Self {
            receipts: PgGoodsReceiptRepo::new(pool.clone(), 0),
            report: PgMaterialReceiptRepo::new(pool.clone()),
            pool,
            user,
            vendor,
            location,
        }
    }

    async fn item(&self, code: &str, item_type: &str, base: &str) -> (Uuid, Uuid) {
        let item: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc, \
             is_stock_tracked) SELECT $1, 'Hàng ' || $1, $2, id, TRUE, TRUE, TRUE FROM uoms \
             WHERE code = $3 RETURNING id",
        )
        .bind(code)
        .bind(item_type)
        .bind(base)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2)")
            .bind(self.vendor)
            .bind(item)
            .execute(&self.pool)
            .await
            .unwrap();
        let zone: Uuid = sqlx::query_scalar(
            "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
             VALUES ($1, $2, $2, $3) RETURNING id",
        )
        .bind(self.location)
        .bind(code)
        .bind(item_type)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let bin = sqlx::query_scalar(
            "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
             VALUES ($1, 'TT', 'TT', 'TEMPORARY') RETURNING id",
        )
        .bind(zone)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (item, bin)
    }

    async fn line(&self, (item, bin): (Uuid, Uuid), uom: &str, qty: &str) -> NewGrLine {
        let uom_id = sqlx::query_scalar("SELECT id FROM uoms WHERE code = $1")
            .bind(uom)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        NewGrLine {
            target: GrLineTarget::Item {
                item_id: item,
                uom_id,
            },
            received_qty: dec(qty),
            invoice_qty: None,
            storage_bin_id: bin,
            vendor_lot: None,
            unit_cost: Some(dec("1000")),
            package_count: None,
            notes: None,
            delivery_note_no: None,
            check: domain::entities::goods_receipt::ReceiptCheck::default(),
        }
    }

    async fn draft(
        &self,
        received_at: &str,
        vendor: Option<Uuid>,
        lines: Vec<NewGrLine>,
    ) -> GoodsReceiptDetail {
        let receipt = NewGoodsReceipt {
            source_type: GrSourceType::Direct,
            vendor_id: vendor,
            seller_name: vendor.is_none().then(|| "Chợ Kim Biên".to_owned()),
            invoice_no: Some("HD-1".into()),
            invoice_date: Some(at(received_at).date_naive()),
            delivery_note_no: None,
            received_at: Some(at(received_at)),
            currency: None,
            exchange_rate: None,
            extra_cost: Decimal::ZERO,
            extra_cost_notes: None,
            notes: None,
            received_by: self.user,
            prefill: None,
            lines,
        };
        done(self.receipts.create(receipt, "test").await.unwrap())
    }

    async fn posted(
        &self,
        received_at: &str,
        vendor: Option<Uuid>,
        lines: Vec<NewGrLine>,
    ) -> GoodsReceiptDetail {
        let d = self.draft(received_at, vendor, lines).await;
        done(
            self.receipts
                .post(d.receipt.id, self.user, "test")
                .await
                .unwrap(),
        )
    }

    async fn qc(&self, lot: Uuid, to_status: &str, created_at: &str) {
        sqlx::query(
            "INSERT INTO lot_status_events (lot_id, from_status, to_status, created_by, \
             created_at) VALUES ($1, NULL, $2, $3, $4)",
        )
        .bind(lot)
        .bind(to_status)
        .bind(self.user)
        .bind(at(created_at))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn november(&self) -> Vec<MaterialReceiptRow> {
        self.report
            .rows("2026-11".parse().unwrap(), 100)
            .await
            .unwrap()
    }
}

fn vendor_lot(code: &str, coa_name: Option<&str>, expiry: &str) -> Option<VendorLotInput> {
    Some(VendorLotInput::New(NewReceiptVendorLot {
        vendor_lot_code: code.into(),
        coa_name: coa_name.map(Into::into),
        manufacturer: Some("CoSeedBioPharm".into()),
        mfg: None,
        expiry: Some(PartialDate::parse(expiry).unwrap()),
        origin: None,
    }))
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn only_posted_raw_materials_and_solvents_of_the_month_in_vietnam(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let gly = fx.item("GLY", "RAW_MATERIAL", "KG").await;
    let eth = fx.item("ETH", "SOLVENT", "L").await;
    let box_ = fx.item("HOP", "PACKAGING", "PCS").await;
    let v = Some(fx.vendor);

    let first = fx
        .posted(
            "2026-10-31T17:00:00Z",
            v,
            vec![
                fx.line(gly, "G", "1500").await,
                fx.line(box_, "PCS", "10").await,
                fx.line(eth, "ML", "2500").await,
            ],
        )
        .await;
    let last = fx
        .posted(
            "2026-11-30T16:59:59Z",
            v,
            vec![fx.line(gly, "KG", "2").await],
        )
        .await;
    let before = vec![fx.line(gly, "KG", "3").await];
    fx.posted("2026-10-31T16:59:59Z", v, before).await;
    let after = vec![fx.line(gly, "KG", "4").await];
    fx.posted("2026-11-30T17:00:00Z", v, after).await;
    let draft = vec![fx.line(gly, "KG", "5").await];
    fx.draft("2026-11-15T03:00:00Z", v, draft).await;
    let wrong = fx
        .posted(
            "2026-11-16T03:00:00Z",
            v,
            vec![fx.line(gly, "KG", "6").await],
        )
        .await;
    done(
        fx.receipts
            .cancel(wrong.receipt.id, fx.user, "nhập nhầm".into(), "test")
            .await
            .unwrap(),
    );

    let rows = fx.november().await;
    let seen: Vec<_> = rows
        .iter()
        .map(|r| {
            (
                r.gr_number.as_str(),
                r.item.code.as_str(),
                r.qty.to_string(),
                r.uom_code.as_str(),
                r.received_on.to_string(),
            )
        })
        .collect();
    let (a, b) = (&first.receipt.gr_number, &last.receipt.gr_number);
    assert_eq!(
        seen,
        [
            (a.as_str(), "GLY", "1.5".into(), "KG", "2026-11-01".into()),
            (a.as_str(), "ETH", "2.5".into(), "L", "2026-11-01".into()),
            (b.as_str(), "GLY", "2".into(), "KG", "2026-11-30".into()),
        ]
    );
    assert_eq!(rows[0].receipt_id, first.receipt.id);
    assert_eq!(
        rows[0].lot.as_ref().unwrap().id,
        first.lines[0].lot.as_ref().unwrap().id
    );
    assert_eq!(
        fx.report
            .rows("2026-11".parse().unwrap(), 2)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(
        fx.report
            .rows("2026-09".parse().unwrap(), 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn names_fall_back_from_coa_to_vendor_to_item(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let gly = fx.item("GLY", "RAW_MATERIAL", "KG").await;
    let wax = fx.item("SAP", "RAW_MATERIAL", "G").await;
    sqlx::query("UPDATE vendor_items SET vendor_item_name = 'Glycerin NCC' WHERE item_id = $1")
        .bind(gly.0)
        .execute(&fx.pool)
        .await
        .unwrap();
    let mut coa = fx.line(gly, "KG", "1").await;
    coa.vendor_lot = vendor_lot("BFD2301", Some("Glycerine USP"), "2031-03");
    let mut unnamed = fx.line(gly, "KG", "1").await;
    unnamed.vendor_lot = vendor_lot("BFD2302", None, "2028-04-22");
    let lines = vec![coa, unnamed, fx.line(wax, "G", "250").await];
    fx.posted("2026-11-02T03:00:00Z", Some(fx.vendor), lines)
        .await;
    let lines = vec![fx.line(gly, "KG", "1").await];
    let market = fx.posted("2026-11-03T03:00:00Z", None, lines).await;

    let rows = fx.november().await;
    let names: Vec<_> = rows
        .iter()
        .map(|r| (r.name.as_str(), r.name_source, r.vendor_name.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("Glycerine USP", NameSource::Coa, "Khang Ngọc"),
            ("Glycerin NCC", NameSource::VendorItem, "Khang Ngọc"),
            ("Hàng SAP", NameSource::Item, "Khang Ngọc"),
            ("Hàng GLY", NameSource::Item, "Chợ Kim Biên"),
        ]
    );
    assert_eq!(rows[0].expiry.unwrap().to_string(), "2031-03");
    assert_eq!(rows[1].expiry.unwrap().to_string(), "2028-04-22");
    assert_eq!(rows[0].manufacturer.as_deref(), Some("CoSeedBioPharm"));
    assert_eq!(rows[0].vendor_lot_code.as_deref(), Some("BFD2301"));
    assert_eq!(
        (rows[2].qty, rows[2].uom_code.as_str()),
        (dec("0.25"), "KG")
    );
    assert!(rows[3].vendor_lot_id.is_none() && rows[3].vendor_lot_code.is_none());

    let attached: Uuid = sqlx::query_scalar(
        "INSERT INTO vendor_lots (item_id, vendor_lot_code, coa_name) \
         VALUES ($1, 'CHO-1', 'Glycerine chợ') RETURNING id",
    )
    .bind(gly.0)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    let lot = market.lines[0].lot.as_ref().unwrap().id;
    PgLotRepo::new(fx.pool.clone())
        .set_vendor_lot(lot, Some(attached), "test")
        .await
        .unwrap();
    let row = fx.november().await.pop().unwrap();
    assert_eq!(
        (row.name.as_str(), row.vendor_lot_id),
        ("Glycerine chợ", Some(attached))
    );

    sqlx::query("UPDATE vendors SET alias = NULL WHERE id = $1")
        .bind(fx.vendor)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        fx.november().await[0].vendor_name,
        "Công ty TNHH Khang Ngọc"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn coa_name_is_locked_once_qc_released_the_lot(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let gly = fx.item("GLY", "RAW_MATERIAL", "KG").await;
    let mut line = fx.line(gly, "KG", "1").await;
    line.vendor_lot = vendor_lot("BFD2301", None, "2031-03");
    let d = fx
        .posted("2026-11-02T03:00:00Z", Some(fx.vendor), vec![line])
        .await;
    let lot = d.lines[0].lot.as_ref().unwrap().id;
    let id = fx.november().await[0].vendor_lot_id.unwrap();
    let repo = PgVendorLotRepo::new(fx.pool.clone());
    let rename = async |name: Option<&str>| {
        let patch = VendorLotPatch {
            coa_name: Some(name.map(Into::into)),
            ..Default::default()
        };
        repo.update(id, patch, "test").await.unwrap()
    };
    let set_status = async |status: &str| {
        sqlx::query(
            "UPDATE lots SET status = $2, released_at = COALESCE(released_at, NOW()), \
             released_by = COALESCE(released_by, $3) WHERE id = $1",
        )
        .bind(lot)
        .bind(status)
        .bind(fx.user)
        .execute(&fx.pool)
        .await
        .unwrap();
    };
    let saved = |w: VendorLotWrite<_>| matches!(w, VendorLotWrite::Done(_));

    set_status("RELEASED").await;
    assert!(
        saved(rename(Some("Glycerine USP")).await),
        "đang trống thì vẫn điền được"
    );
    assert!(saved(rename(Some("Glycerine USP")).await));
    for name in [Some("Tên khác"), None] {
        assert!(matches!(
            rename(name).await,
            VendorLotWrite::CoaNameLocked(lots) if lots.len() == 1
        ));
    }
    set_status("QUARANTINE").await;
    assert!(saved(rename(Some("Tên khác")).await));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn the_first_qc_result_is_kept(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let gly = fx.item("GLY", "RAW_MATERIAL", "KG").await;
    let mut lines = Vec::new();
    for _ in 0..4 {
        lines.push(fx.line(gly, "KG", "1").await);
    }
    let d = fx
        .posted("2026-11-02T03:00:00Z", Some(fx.vendor), lines)
        .await;
    let lots: Vec<_> = d.lines.iter().map(|l| l.lot.as_ref().unwrap().id).collect();
    fx.qc(lots[0], "RELEASED", "2026-11-03T03:00:00Z").await;
    fx.qc(lots[0], "REJECTED", "2026-12-03T03:00:00Z").await;
    fx.qc(lots[1], "REJECTED", "2026-11-03T03:00:00Z").await;
    fx.qc(lots[1], "QUARANTINE", "2026-11-04T03:00:00Z").await;
    fx.qc(lots[1], "RELEASED", "2026-11-05T03:00:00Z").await;
    fx.qc(lots[2], "QUARANTINE", "2026-11-03T03:00:00Z").await;

    let results: Vec<_> = fx.november().await.iter().map(|r| r.qc_result).collect();
    assert_eq!(
        results,
        [
            Some(FirstQcResult::Passed),
            Some(FirstQcResult::Failed),
            None,
            None
        ]
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn signers_are_saved_and_audited(pool: PgPool) {
    let fx = Fx::new(pool).await;
    assert_eq!(fx.report.signers().await.unwrap(), ReportSigners::default());
    let names = ["Nguyễn Văn A", "", "Lê C", "Phạm D"].map(str::to_owned);
    let actor = fx.user.to_string();
    let saved = fx
        .report
        .save_signers(&names, Some(fx.user), &actor)
        .await
        .unwrap();
    assert_eq!(saved.names, names);
    assert_eq!(saved.updated_by.as_ref().unwrap().id, fx.user);
    assert!(saved.updated_at.is_some());
    assert_eq!(fx.report.signers().await.unwrap(), saved);

    let mut changed = names.clone();
    changed[3] = String::new();
    for _ in 0..2 {
        let again = fx
            .report
            .save_signers(&changed, Some(fx.user), &actor)
            .await
            .unwrap();
        assert_eq!(again.names, changed);
    }
    let log = PgAuditLogRepo::new(fx.pool.clone())
        .list(
            &AuditLogFilter {
                table_name: Some("report_signers".into()),
                record_id: None,
                action: None,
                changed_by: None,
                transaction_id: None,
                from: Utc::now() - chrono::Duration::days(1),
                until: Utc::now() + chrono::Duration::days(1),
            },
            None,
            50,
        )
        .await
        .unwrap();
    let count = |action| log.items.iter().filter(|e| e.action == action).count();
    assert_eq!(
        (count(AuditAction::Insert), count(AuditAction::Update)),
        (4, 1)
    );
}
