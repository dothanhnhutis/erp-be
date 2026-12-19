use domain::{
    entities::dossier::{
        Dossier, DossierBatch, DossierGap, DossierInvoiceSource, DossierLimits, DossierMaterial,
    },
    repositories::dossier::DossierRepo,
};
use infrastructure::{repositories::production::dossier::PgDossierRepo, seed::system::sync_system};
use rust_decimal::Decimal;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

struct Fx {
    pool: PgPool,
    user: Uuid,
    kg: Uuid,
    vendor: Uuid,
}

struct Bought {
    lot: Uuid,
    gr_line: Uuid,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user = sqlx::query_scalar(
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('a@test.vn', 'a', 'ACTIVE', 'x') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let kg = sqlx::query_scalar("SELECT id FROM uoms WHERE code = 'KG'")
            .fetch_one(&pool)
            .await
            .unwrap();
        let vendor = sqlx::query_scalar(
            "INSERT INTO vendors (code, name, alias) \
             VALUES ('V1', 'Công ty TNHH Khang Ngọc', 'Khang Ngọc') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        Self {
            pool,
            user,
            kg,
            vendor,
        }
    }

    async fn raw(&self) -> Transaction<'static, Postgres> {
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::query("SET LOCAL session_replication_role = replica")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx
    }

    async fn item(&self, code: &str, item_type: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id) \
             VALUES ($1, $1, $2, $3) RETURNING id",
        )
        .bind(code)
        .bind(item_type)
        .bind(self.kg)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn file(&self, name: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO files (original_name, mime_type, destination, file_name, path, size, \
             uploaded_by) VALUES ($1, 'application/pdf', 'x', $1, 'x/' || $1, 100, $2) \
             RETURNING id",
        )
        .bind(name)
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn order(&self, number: &str, item: Uuid) -> Uuid {
        let mut tx = self.raw().await;
        let bom: Uuid = sqlx::query_scalar(
            "INSERT INTO boms (item_id, production_type, version, output_qty, uom_id, uom_code, \
             uom_name, conversion_factor, effective_from, created_by) \
             VALUES ($1, 'COMPOUNDING', (SELECT count(*)::INT + 1 FROM boms WHERE item_id = $1), \
                     1, $2, 'KG', 'Kg', 1, '2026-12-01', $3) RETURNING id",
        )
        .bind(item)
        .bind(self.kg)
        .bind(self.user)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let id = sqlx::query_scalar(
            "INSERT INTO production_orders (order_number, production_type, item_id, bom_id, \
             batch_no, planned_qty, uom_id, uom_code, uom_name, conversion_factor, \
             planned_start, planned_end, created_by) \
             VALUES ('MO-' || $1, 'COMPOUNDING', $2, $3, $1, 1, $4, 'KG', 'Kg', 1, \
                     '2026-12-01', '2026-12-02', $5) RETURNING id",
        )
        .bind(number)
        .bind(item)
        .bind(bom)
        .bind(self.kg)
        .bind(self.user)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    async fn produced(&self, item: Uuid, code: &str, order: Uuid) -> Uuid {
        let mut tx = self.raw().await;
        let id = sqlx::query_scalar(
            "INSERT INTO lots (lot_code, item_id, unit_cost_vnd, received_at, \
             production_order_id) VALUES ($1, $2, 0, now(), $3) RETURNING id",
        )
        .bind(code)
        .bind(item)
        .bind(order)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    async fn vendor_lot(&self, item: Uuid, code: &str, coa: Option<Uuid>) -> Uuid {
        let mut tx = self.raw().await;
        let id = sqlx::query_scalar(
            "WITH vl AS ( \
                 INSERT INTO vendor_lots (item_id, vendor_id, vendor_lot_code, coa_file_id) \
                 VALUES ($1, $2, 'NCC-' || $3, $4) RETURNING id) \
             INSERT INTO lots (lot_code, item_id, vendor_lot_id, unit_cost_vnd, received_at) \
             SELECT $3, $1, vl.id, 0, now() FROM vl RETURNING id",
        )
        .bind(item)
        .bind(self.vendor)
        .bind(code)
        .bind(coa)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    async fn bought(
        &self,
        item: Uuid,
        code: &str,
        coa: Option<Uuid>,
        invoice_no: &str,
        invoice_file: Option<Uuid>,
    ) -> Bought {
        let lot = self.vendor_lot(item, code, coa).await;
        let mut tx = self.raw().await;
        let gr_line = sqlx::query_scalar(
            "WITH gr AS ( \
                 INSERT INTO goods_receipts (gr_number, source_type, vendor_id, invoice_no, \
                     invoice_date, invoice_file_id, received_by, status, posted_at, posted_by) \
                 VALUES ('GR-' || $1, 'DIRECT', $2, $3, '2026-12-01', $4, $5, 'POSTED', now(), $5) \
                 RETURNING id) \
             INSERT INTO goods_receipt_lines (gr_id, line_no, item_id, uom_id, uom_code, \
                 uom_name, conversion_factor, received_qty, invoice_qty, storage_bin_id, lot_id, \
                 exchange_rate) \
             SELECT id, 1, $6, $7, 'KG', 'Kg', 1, 10, 10, uuidv7(), $8, 1 FROM gr RETURNING id",
        )
        .bind(code)
        .bind(self.vendor)
        .bind(invoice_no)
        .bind(invoice_file)
        .bind(self.user)
        .bind(item)
        .bind(self.kg)
        .bind(lot)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        Bought { lot, gr_line }
    }

    async fn vendor_invoice(
        &self,
        number: &str,
        cancelled: bool,
        pdf: Option<Uuid>,
        xml: Option<Uuid>,
        lines: &[&Bought],
    ) {
        let mut tx = self.raw().await;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO vendor_invoices (invoice_number, vendor_id, number, invoice_date, \
                 file_id, xml_file_id, created_by, status, match_status, submitted_at, \
                 submitted_by, posted_at, posted_by, cancelled_at, cancelled_by, cancel_reason) \
             VALUES ('VI-' || $1, $2, $1, '2026-12-02', $3, $4, $5, \
                     CASE WHEN $6 THEN 'CANCELLED' ELSE 'POSTED' END, 'MATCHED', now(), $5, \
                     now(), $5, CASE WHEN $6 THEN now() END, CASE WHEN $6 THEN $5 END, \
                     CASE WHEN $6 THEN 'nhập nhầm' END) RETURNING id",
        )
        .bind(number)
        .bind(self.vendor)
        .bind(pdf)
        .bind(xml)
        .bind(self.user)
        .bind(cancelled)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        for (index, line) in (1..).zip(lines) {
            sqlx::query(
                "INSERT INTO vendor_invoice_lines (invoice_id, line_no, line_type, gr_line_id, \
                     item_id, uom_id, uom_code, uom_name, conversion_factor, qty, unit_price) \
                 SELECT $1, $2, 'GOODS', id, item_id, uom_id, uom_code, uom_name, \
                        conversion_factor, 10, 1000 \
                 FROM goods_receipt_lines WHERE id = $3",
            )
            .bind(id)
            .bind(index)
            .bind(line.gr_line)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
    }

    async fn issue(&self, order: Uuid, lot: Uuid, qty: i32) {
        let mut tx = self.raw().await;
        sqlx::query(
            "WITH gi AS ( \
                 INSERT INTO stock_issues (issue_number, issue_type, production_order_id, status, \
                     posted_at, posted_by, created_by) \
                 VALUES (right(uuidv7()::TEXT, 12), 'PRODUCTION', $1, 'POSTED', now(), $2, $2) \
                 RETURNING id), \
             line AS ( \
                 INSERT INTO stock_issue_lines (issue_id, line_no, item_id, lot_id, \
                     storage_bin_id, uom_id, uom_code, uom_name, conversion_factor, qty, \
                     planned_qty) \
                 SELECT gi.id, 1, l.item_id, l.id, uuidv7(), $3, 'KG', 'Kg', 1, $5, $5 \
                 FROM gi, lots l WHERE l.id = $4 RETURNING id, item_id, lot_id, storage_bin_id) \
             INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
                 qty_base, unit_cost_vnd, value_vnd, issue_line_id, created_by) \
             SELECT 'ISSUE', item_id, lot_id, storage_bin_id, -$5, 0, 0, id, $2 FROM line",
        )
        .bind(order)
        .bind(self.user)
        .bind(self.kg)
        .bind(lot)
        .bind(qty)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn give_back(&self, order: Uuid, lot: Uuid, qty: i32) {
        let mut tx = self.raw().await;
        sqlx::query(
            "WITH rt AS ( \
                 INSERT INTO production_returns (return_number, production_order_id, \
                     returned_at, created_by) \
                 VALUES (right(uuidv7()::TEXT, 12), $1, now(), $2) RETURNING id), \
             line AS ( \
                 INSERT INTO production_return_lines (return_id, line_no, material_id, item_id, \
                     lot_id, storage_bin_id, uom_id, uom_code, uom_name, conversion_factor, qty) \
                 SELECT rt.id, 1, uuidv7(), l.item_id, l.id, uuidv7(), $3, 'KG', 'Kg', 1, $5 \
                 FROM rt, lots l WHERE l.id = $4 RETURNING id, item_id, lot_id, storage_bin_id) \
             INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
                 qty_base, unit_cost_vnd, value_vnd, production_return_line_id, created_by) \
             SELECT 'PRODUCTION_RETURN', item_id, lot_id, storage_bin_id, $5, 0, 0, id, $2 FROM line",
        )
        .bind(order)
        .bind(self.user)
        .bind(self.kg)
        .bind(lot)
        .bind(qty)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn dossier(&self, order: Uuid) -> Dossier {
        PgDossierRepo::new(self.pool.clone())
            .find(order)
            .await
            .unwrap()
            .unwrap()
    }
}

fn batch_nos(d: &Dossier) -> Vec<&str> {
    d.batches
        .iter()
        .map(|b| b.order.batch_no.as_str())
        .collect()
}

fn lot_codes(b: &DossierBatch) -> Vec<&str> {
    b.materials.iter().map(|m| m.lot_code.as_str()).collect()
}

fn material<'a>(b: &'a DossierBatch, lot_code: &str) -> &'a DossierMaterial {
    b.materials
        .iter()
        .find(|m| m.lot_code == lot_code)
        .unwrap_or_else(|| panic!("không có lô {lot_code}"))
}

fn invoice_files(m: &DossierMaterial) -> Vec<(DossierInvoiceSource, Vec<&str>)> {
    m.invoices
        .iter()
        .map(|i| {
            (
                i.source,
                i.files.iter().map(|f| f.original_name.as_str()).collect(),
            )
        })
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn finished_batch_gathers_shared_semi_finished_batches_once(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let raw = fx.item("NIA", "RAW_MATERIAL").await;
    let bottle = fx.item("CHAI", "PACKAGING").await;
    let semi = fx.item("BTP", "SEMI_FINISHED").await;
    let finished = fx.item("SERUM", "FINISHED_GOOD").await;

    let base = fx.order("BASE", semi).await;
    let left = fx.order("B1", semi).await;
    let right = fx.order("B2", semi).await;
    let top = fx.order("TP", finished).await;
    let unrelated = fx.order("KHAC", semi).await;

    let coa = fx.file("coa.pdf").await;
    let nia = fx.bought(raw, "N1", Some(coa), "HD1", None).await;
    let chai = fx.bought(bottle, "C1", None, "HD2", None).await;
    let returned = fx.bought(raw, "N2", None, "HD3", None).await;
    let base_lot = fx.produced(semi, "BASE-L", base).await;
    let left_lot = fx.produced(semi, "B1-L", left).await;
    let right_lot = fx.produced(semi, "B2-L", right).await;

    fx.issue(base, nia.lot, 6).await;
    fx.issue(base, nia.lot, 4).await;
    fx.give_back(base, nia.lot, 3).await;
    fx.issue(left, base_lot, 2).await;
    fx.issue(right, base_lot, 2).await;
    fx.issue(right, returned.lot, 5).await;
    fx.give_back(right, returned.lot, 5).await;
    fx.issue(top, right_lot, 1).await;
    fx.issue(top, left_lot, 1).await;
    fx.issue(top, chai.lot, 100).await;
    fx.issue(unrelated, nia.lot, 1).await;

    let d = fx.dossier(top).await;
    assert!(!d.truncated);
    assert_eq!(batch_nos(&d), ["TP", "B1", "B2", "BASE"]);
    assert_eq!(lot_codes(&d.batches[0]), ["B1-L", "B2-L", "C1"]);
    assert_eq!(
        lot_codes(&d.batches[2]),
        ["BASE-L"],
        "trả lại hết thì không tính"
    );

    let made = material(&d.batches[0], "B1-L");
    assert_eq!(made.produced_by_order_id, Some(left));
    assert!(made.vendor_lot.is_none() && made.receipt.is_none());
    assert!(made.missing().is_empty());
    assert_eq!(
        material(&d.batches[0], "C1").missing(),
        [DossierGap::Invoice],
        "bao bì không báo thiếu COA"
    );

    let used = material(&d.batches[3], "N1");
    assert_eq!(used.qty_base, Decimal::from(7));
    assert_eq!(used.vendor_name.as_deref(), Some("Khang Ngọc"));
    assert_eq!(used.vendor_lot.as_ref().unwrap().vendor_lot_code, "NCC-N1");
    assert_eq!(used.receipt.as_ref().unwrap().gr_number, "GR-N1");
    let coa_file = used.coa.as_ref().unwrap();
    assert_eq!(
        (coa_file.key.as_str(), coa_file.size_bytes),
        ("x/coa.pdf", 100)
    );
    assert_eq!(used.missing(), [DossierGap::Invoice]);

    assert_eq!(batch_nos(&fx.dossier(base).await), ["BASE"]);
    assert!(
        PgDossierRepo::new(fx.pool.clone())
            .find(Uuid::now_v7())
            .await
            .unwrap()
            .is_none()
    );

    let shallow = PgDossierRepo::with_limits(
        fx.pool.clone(),
        DossierLimits {
            max_depth: 1,
            max_orders: 10,
        },
    );
    let d = shallow.find(top).await.unwrap().unwrap();
    assert!(d.truncated);
    assert_eq!(batch_nos(&d), ["TP", "B1", "B2"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn batches_feeding_each_other_do_not_loop(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let semi = fx.item("BTP", "SEMI_FINISHED").await;
    let a = fx.order("A", semi).await;
    let b = fx.order("B", semi).await;
    let a_lot = fx.produced(semi, "A-L", a).await;
    let b_lot = fx.produced(semi, "B-L", b).await;
    fx.issue(a, b_lot, 1).await;
    fx.issue(b, a_lot, 1).await;

    let d = fx.dossier(a).await;
    assert_eq!(batch_nos(&d), ["A", "B"]);
    assert!(!d.truncated);
}

#[sqlx::test(migrations = "./migrations")]
async fn invoices_come_from_live_vendor_invoices_and_receipts(pool: PgPool) {
    use DossierInvoiceSource::*;
    let fx = Fx::new(pool).await;
    let raw = fx.item("NIA", "RAW_MATERIAL").await;
    let semi = fx.item("BTP", "SEMI_FINISHED").await;
    let order = fx.order("B1", semi).await;

    let gr_same = fx.file("gr-same.pdf").await;
    let gr_other = fx.file("gr-other.pdf").await;
    let gr_bare = fx.file("gr-bare.pdf").await;
    let same = fx.bought(raw, "SAME", None, "0000123", Some(gr_same)).await;
    let other = fx.bought(raw, "OTHER", None, "999", Some(gr_other)).await;
    let cancelled = fx.bought(raw, "CANCELLED", None, "5", None).await;
    let bare = fx.bought(raw, "BARE", None, "77", Some(gr_bare)).await;
    let opening = fx.vendor_lot(raw, "OPENING", None).await;

    let pdf = fx.file("vi-123.pdf").await;
    let xml = fx.file("vi-123.xml").await;
    let void = fx.file("vi-5.pdf").await;
    fx.vendor_invoice("123", false, Some(pdf), Some(xml), &[&same, &other])
        .await;
    fx.vendor_invoice("5", true, Some(void), None, &[&cancelled])
        .await;
    fx.vendor_invoice("77", false, None, None, &[&bare]).await;

    for lot in [same.lot, other.lot, cancelled.lot, bare.lot, opening] {
        fx.issue(order, lot, 1).await;
    }
    let d = fx.dossier(order).await;
    let batch = &d.batches[0];
    let both = vec!["vi-123.pdf", "vi-123.xml"];

    assert_eq!(
        invoice_files(material(batch, "SAME")),
        [(VendorInvoice, both.clone())],
        "trùng số thì lấy hoá đơn NCC"
    );
    assert_eq!(
        invoice_files(material(batch, "OTHER")),
        [(VendorInvoice, both), (GoodsReceipt, vec!["gr-other.pdf"])]
    );
    let gone = material(batch, "CANCELLED");
    assert!(gone.invoices.is_empty(), "hoá đơn huỷ không lấy");
    assert_eq!(gone.missing(), [DossierGap::Coa, DossierGap::Invoice]);
    let bare = material(batch, "BARE");
    assert_eq!(
        invoice_files(bare),
        [(VendorInvoice, vec![]), (GoodsReceipt, vec!["gr-bare.pdf"])]
    );
    assert_eq!(bare.missing(), [DossierGap::Coa]);
    let opening = material(batch, "OPENING");
    assert!(opening.receipt.is_none());
    assert_eq!(opening.vendor_name.as_deref(), Some("Khang Ngọc"));
    assert_eq!(
        opening.missing(),
        [DossierGap::Coa, DossierGap::Invoice],
        "tồn đầu kỳ không có phiếu nhập"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn passed_reevaluations_of_used_lots_are_included(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let raw = fx.item("NIA", "RAW_MATERIAL").await;
    let semi = fx.item("BTP", "SEMI_FINISHED").await;
    let order = fx.order("B1", semi).await;
    let used = fx.vendor_lot(raw, "USED", None).await;
    let unused = fx.vendor_lot(raw, "UNUSED", None).await;
    for (lot, name, result, expiry) in [
        (used, "gia-han.pdf", "PASS", Some("2028-01-01")),
        (used, "khong-dat.pdf", "FAIL", None),
        (unused, "lo-khac.pdf", "PASS", None),
    ] {
        sqlx::query(
            "INSERT INTO lot_reevaluations (lot_id, method, tested_on, result, new_expiry_date, \
             file_id, created_by) VALUES ($1, 'IN_HOUSE', '2026-12-01', $2, $3::DATE, $4, $5)",
        )
        .bind(lot)
        .bind(result)
        .bind(expiry)
        .bind(fx.file(name).await)
        .bind(fx.user)
        .execute(&fx.pool)
        .await
        .unwrap();
    }
    fx.issue(order, used, 1).await;

    let d = fx.dossier(order).await;
    let found = &material(&d.batches[0], "USED").reevaluations;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].file.original_name, "gia-han.pdf");
    assert_eq!(found[0].new_expiry_date.unwrap().to_string(), "2028-01-01");
}
