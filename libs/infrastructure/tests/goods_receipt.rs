use domain::{
    entities::{
        currency::Currency,
        document_event::{DocumentAction, DocumentEventRecord},
        goods_receipt::{GoodsReceiptDetail, GrSourceType},
        notification::{NotificationEntity, NotificationType},
        purchase_order::PoStatus,
        stock::{LotStatus, PartialDate, StockDocStatus},
    },
    pagination::PageRequest,
    repositories::{
        RepoError,
        goods_receipt::{
            CHK_GOODS_RECEIPTS_INVOICE, GoodsReceiptFilter, GoodsReceiptPatch, GoodsReceiptRepo,
            GrLinePatch, GrLineRejection, GrLineTarget, GrWrite, NewGoodsReceipt, NewGrLine,
            NewReceiptVendorLot, PoPrefill, PoRejection, VendorLotInput,
        },
        notification::{NotificationDispatchRepo, NotificationFacts},
        purchasing::{PoWrite, PurchaseOrderRepo},
        stock::NewCoaFile,
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo, purchasing::purchase_order::PgPurchaseOrderRepo,
        stock::receipt::PgGoodsReceiptRepo,
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

async fn recall_jobs(pool: &PgPool, entity_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payload->>'entity_type' FROM outbox_events \
         WHERE topic = 'notification.recall' AND payload->>'entity_id' = $1::TEXT",
    )
    .bind(entity_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn notification_jobs(pool: &PgPool, entity_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payload->>'type' FROM outbox_events \
         WHERE topic = 'notification.create' AND payload->>'entity_id' = $1::TEXT \
         ORDER BY created_at",
    )
    .bind(entity_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

struct Fx {
    pool: PgPool,
    repo: PgGoodsReceiptRepo,
    user: Uuid,
    actor: String,
    kg: Uuid,
    g: Uuid,
    l: Uuid,
    pcs: Uuid,
    gly: Uuid,
    chai: Uuid,
    ro: Uuid,
    v1: Uuid,
    v2: Uuid,
    k1: Uuid,
    k2: Uuid,
    tt: Uuid,
    a01: Uuid,
    x01: Uuid,
    btt: Uuid,
    p01: Uuid,
}

async fn id(pool: &PgPool, sql: &str) -> Uuid {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(pool)
        .await
        .unwrap()
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user = id(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('kho@test.vn', 'kho', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let uom = |code: &'static str| {
            let pool = pool.clone();
            async move { id(&pool, &format!("SELECT id FROM uoms WHERE code = '{code}'")).await }
        };
        let (kg, g, l, pcs) = (
            uom("KG").await,
            uom("G").await,
            uom("L").await,
            uom("PCS").await,
        );
        let item = |code: &'static str, item_type: &'static str, base: Uuid, qc: bool, tracked| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                     requires_qc, is_stock_tracked) VALUES ($1, $1, $2, $3, $4, $4, $5) \
                     RETURNING id",
                )
                .bind(code)
                .bind(item_type)
                .bind(base)
                .bind(qc)
                .bind(tracked)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let gly = item("GLY", "RAW_MATERIAL", kg, true, true).await;
        let chai = item("CHAI", "PACKAGING", pcs, false, true).await;
        let ro = item("RO", "RAW_MATERIAL", kg, false, false).await;
        let v1 = id(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V1', 'V1') RETURNING id",
        )
        .await;
        let v2 = id(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V2', 'V2') RETURNING id",
        )
        .await;
        for (vendor, item) in [(v1, gly), (v1, chai), (v2, gly)] {
            sqlx::query("INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2)")
                .bind(vendor)
                .bind(item)
                .execute(&pool)
                .await
                .unwrap();
        }
        let mut bins = Vec::new();
        let mut locations = Vec::new();
        for (location, zones) in [
            (
                "K1",
                &[
                    (
                        "NL",
                        "RAW_MATERIAL",
                        &[
                            ("TT", "TEMPORARY", true),
                            ("A01", "PRESERVATION", true),
                            ("X01", "PRESERVATION", false),
                        ][..],
                    ),
                    (
                        "BB",
                        "PACKAGING",
                        &[("BTT", "TEMPORARY", true), ("P01", "PRESERVATION", true)][..],
                    ),
                ][..],
            ),
            (
                "K2",
                &[("NL", "RAW_MATERIAL", &[("A01", "PRESERVATION", true)][..])][..],
            ),
        ] {
            let lo: Uuid = sqlx::query_scalar(
                "INSERT INTO locations (code, name) VALUES ($1, $1) RETURNING id",
            )
            .bind(location)
            .fetch_one(&pool)
            .await
            .unwrap();
            locations.push(lo);
            for (zone, zone_type, list) in zones {
                let zone: Uuid = sqlx::query_scalar(
                    "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                     VALUES ($1, $2, $2, $3) RETURNING id",
                )
                .bind(lo)
                .bind(zone)
                .bind(zone_type)
                .fetch_one(&pool)
                .await
                .unwrap();
                for (code, bin_type, active) in *list {
                    bins.push(
                        sqlx::query_scalar::<_, Uuid>(
                            "INSERT INTO storage_bins (zone_id, code, name, bin_type, is_active) \
                             VALUES ($1, $2, $2, $3, $4) RETURNING id",
                        )
                        .bind(zone)
                        .bind(code)
                        .bind(bin_type)
                        .bind(active)
                        .fetch_one(&pool)
                        .await
                        .unwrap(),
                    );
                }
            }
        }
        Self {
            repo: PgGoodsReceiptRepo::new(pool.clone(), 0),
            pool,
            user,
            actor: user.to_string(),
            kg,
            g,
            l,
            pcs,
            gly,
            chai,
            ro,
            v1,
            v2,
            k1: locations[0],
            k2: locations[1],
            tt: bins[0],
            a01: bins[1],
            x01: bins[2],
            btt: bins[3],
            p01: bins[4],
        }
    }

    async fn po(
        &self,
        vendor: Uuid,
        currency: &str,
        rate: &str,
        status: &str,
        lines: &[(Uuid, Uuid, &str, &str)],
    ) -> (Uuid, String, Vec<Uuid>) {
        let (po, number): (Uuid, String) = sqlx::query_as(
            "INSERT INTO purchase_orders (po_number, vendor_id, status, order_date, currency, \
             exchange_rate, created_by, confirmed_by, confirmed_at) \
             VALUES ('PO-' || left(gen_random_uuid()::TEXT, 8), $1, $2, CURRENT_DATE, $3, \
                     $4::NUMERIC, $5, CASE WHEN $2 = 'DRAFT' THEN NULL ELSE $5 END, \
                     CASE WHEN $2 = 'DRAFT' THEN NULL ELSE now() END) \
             RETURNING id, po_number",
        )
        .bind(vendor)
        .bind(status)
        .bind(currency)
        .bind(rate)
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let mut ids = Vec::new();
        for (line_no, (item, uom, qty, price)) in (1..).zip(lines) {
            ids.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO purchase_order_lines (po_id, line_no, item_id, uom_id, uom_code, \
                     uom_name, conversion_factor, ordered_qty, unit_price) \
                     SELECT $1, $2, $3, u.id, u.code, u.name, 1, $5::NUMERIC, $6::NUMERIC \
                     FROM uoms u WHERE u.id = $4 RETURNING id",
                )
                .bind(po)
                .bind(line_no)
                .bind(item)
                .bind(uom)
                .bind(qty)
                .bind(price)
                .fetch_one(&self.pool)
                .await
                .unwrap(),
            );
        }
        (po, number, ids)
    }

    fn header(&self, source_type: GrSourceType, vendor_id: Option<Uuid>) -> NewGoodsReceipt {
        NewGoodsReceipt {
            source_type,
            vendor_id,
            seller_name: vendor_id.is_none().then(|| "Chợ Kim Biên".to_owned()),
            invoice_no: None,
            invoice_date: None,
            delivery_note_no: None,
            received_at: None,
            currency: None,
            exchange_rate: None,
            extra_cost: Decimal::ZERO,
            extra_cost_notes: None,
            notes: None,
            received_by: self.user,
            prefill: None,
            lines: Vec::new(),
        }
    }

    fn po_receipt(&self, vendor: Uuid, lines: Vec<NewGrLine>) -> NewGoodsReceipt {
        NewGoodsReceipt {
            lines,
            ..self.header(GrSourceType::PurchaseOrder, Some(vendor))
        }
    }

    fn prefill(&self, vendor: Uuid, po_ids: Vec<Uuid>, location_id: Uuid) -> NewGoodsReceipt {
        NewGoodsReceipt {
            prefill: Some(PoPrefill {
                po_ids,
                location_id,
                receiving_bin_ids: Vec::new(),
            }),
            ..self.header(GrSourceType::PurchaseOrder, Some(vendor))
        }
    }

    fn po_line(&self, po_line: Uuid, qty: &str, bin: Uuid) -> NewGrLine {
        NewGrLine {
            target: GrLineTarget::PoLine(po_line),
            received_qty: dec(qty),
            invoice_qty: None,
            storage_bin_id: bin,
            vendor_lot: None,
            unit_cost: None,
            package_count: None,
            notes: None,
            delivery_note_no: None,
            check: domain::entities::goods_receipt::ReceiptCheck::default(),
        }
    }

    fn direct(&self, item: Uuid, uom: Uuid, qty: &str, bin: Uuid, cost: &str) -> NewGrLine {
        NewGrLine {
            target: GrLineTarget::Item {
                item_id: item,
                uom_id: uom,
            },
            received_qty: dec(qty),
            invoice_qty: None,
            storage_bin_id: bin,
            vendor_lot: None,
            unit_cost: Some(dec(cost)),
            package_count: None,
            notes: None,
            delivery_note_no: None,
            check: domain::entities::goods_receipt::ReceiptCheck::default(),
        }
    }

    async fn create(&self, receipt: NewGoodsReceipt) -> GrWrite<GoodsReceiptDetail> {
        self.repo.create(receipt, &self.actor).await.unwrap()
    }

    async fn draft(&self, receipt: NewGoodsReceipt) -> GoodsReceiptDetail {
        done(self.create(receipt).await)
    }

    async fn post(&self, id: Uuid) -> GrWrite<GoodsReceiptDetail> {
        self.repo.post(id, self.user, &self.actor).await.unwrap()
    }

    async fn cancel(&self, id: Uuid) -> GrWrite<GoodsReceiptDetail> {
        self.repo
            .cancel(id, self.user, "nhập nhầm".into(), &self.actor)
            .await
            .unwrap()
    }

    async fn update(&self, id: Uuid, patch: GoodsReceiptPatch) -> GrWrite<GoodsReceiptDetail> {
        self.repo.update(id, patch, &self.actor).await.unwrap()
    }

    async fn update_line(
        &self,
        id: Uuid,
        line: Uuid,
        patch: GrLinePatch,
    ) -> GrWrite<GoodsReceiptDetail> {
        self.repo
            .update_line(id, line, patch, &self.actor)
            .await
            .unwrap()
    }

    async fn posted_direct(&self, lines: Vec<NewGrLine>) -> GoodsReceiptDetail {
        let d = self
            .draft(NewGoodsReceipt {
                invoice_no: Some("HD-1".into()),
                invoice_date: Some(chrono::Utc::now().date_naive()),
                lines,
                ..self.header(GrSourceType::Direct, Some(self.v1))
            })
            .await;
        done(self.post(d.receipt.id).await)
    }

    async fn po_state(&self, po: Uuid) -> (String, Vec<Decimal>) {
        let status = sqlx::query_scalar("SELECT status FROM purchase_orders WHERE id = $1")
            .bind(po)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        let received: Vec<Decimal> = sqlx::query_scalar(
            "SELECT received_qty FROM purchase_order_lines WHERE po_id = $1 ORDER BY line_no",
        )
        .bind(po)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        (
            status,
            received.into_iter().map(|q| q.normalize()).collect(),
        )
    }

    async fn balance(&self, lot: Uuid, bin: Uuid) -> Decimal {
        sqlx::query_scalar::<_, Decimal>(
            "SELECT COALESCE((SELECT qty_base FROM stock_balances \
             WHERE lot_id = $1 AND storage_bin_id = $2), 0)",
        )
        .bind(lot)
        .bind(bin)
        .fetch_one(&self.pool)
        .await
        .unwrap()
        .normalize()
    }

    async fn issue(&self, item: Uuid, uom: Uuid, lot: Uuid, bin: Uuid, qty: &str) {
        let issue: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_issues (issue_number, issue_type, created_by) \
             VALUES ('GI-' || left(gen_random_uuid()::TEXT, 8), 'QC_SAMPLE', $1) RETURNING id",
        )
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let line: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_issue_lines (issue_id, line_no, item_id, lot_id, storage_bin_id, \
             uom_id, uom_code, uom_name, conversion_factor, qty, planned_qty) \
             VALUES ($1, 1, $2, $3, $4, $5, 'X', 'X', 1, $6::NUMERIC, $6::NUMERIC) RETURNING id",
        )
        .bind(issue)
        .bind(item)
        .bind(lot)
        .bind(bin)
        .bind(uom)
        .bind(qty)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
             qty_base, unit_cost_vnd, issue_line_id, created_by) \
             SELECT 'ISSUE', $1, $2, $3, -$4::NUMERIC, l.unit_cost_vnd, $5, $6 \
             FROM lots l WHERE l.id = $2",
        )
        .bind(item)
        .bind(lot)
        .bind(bin)
        .bind(qty)
        .bind(line)
        .bind(self.user)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn done<T: std::fmt::Debug>(w: GrWrite<T>) -> T {
    match w {
        GrWrite::Done(v) => v,
        other => panic!("cần Done, nhận {other:?}"),
    }
}

fn rejected<T: std::fmt::Debug>(w: GrWrite<T>) -> Vec<(i32, GrLineRejection)> {
    match w {
        GrWrite::LinesRejected(r) => r,
        other => panic!("cần LinesRejected, nhận {other:?}"),
    }
}

fn over(po_number: &str, po_line_no: i32, remaining: &str, uom_code: &str) -> GrLineRejection {
    GrLineRejection::OverReceipt {
        po_number: po_number.into(),
        po_line_no,
        remaining: dec(remaining),
        uom_code: uom_code.into(),
    }
}

type Trail = Vec<(DocumentAction, Option<String>, Uuid)>;

fn trail(events: &[DocumentEventRecord]) -> Trail {
    events
        .iter()
        .map(|e| (e.action, e.reason.clone(), e.created_by.id))
        .collect()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn po_receipt_prefills_posts_lots_and_updates_the_order(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (po, po_number, po_lines) = fx
        .po(
            fx.v1,
            "VND",
            "1",
            "CONFIRMED",
            &[
                (fx.gly, fx.kg, "100", "50000"),
                (fx.chai, fx.pcs, "1000", "2000"),
            ],
        )
        .await;

    let d = fx.draft(fx.prefill(fx.v1, vec![po], fx.k1)).await;
    assert!(
        d.receipt.gr_number.starts_with("GR"),
        "{}",
        d.receipt.gr_number
    );
    assert_eq!(d.receipt.status, StockDocStatus::Draft);
    assert_eq!(
        (d.receipt.currency, d.receipt.exchange_rate),
        (Currency::Vnd, Decimal::ONE)
    );
    assert_eq!(d.receipt.po_numbers, std::slice::from_ref(&po_number));
    let bins: Vec<_> = d.lines.iter().map(|l| l.bin.id).collect();
    assert_eq!(bins, [fx.tt, fx.btt]);
    let qtys: Vec<_> = d.lines.iter().map(|l| l.received_qty.normalize()).collect();
    assert_eq!(qtys, [dec("100"), dec("1000")]);
    assert_eq!(d.lines[0].unit_cost.normalize(), dec("50000"));
    assert_eq!(d.lines[0].po_line.as_ref().unwrap().id, po_lines[0]);
    assert!(d.lines[0].requires_qc && !d.lines[1].requires_qc);

    let ids: Vec<Uuid> = d.lines.iter().map(|l| l.id).collect();
    let flipped: Vec<Uuid> = ids.iter().rev().copied().collect();
    let GrWrite::Done(moved) = fx
        .repo
        .reorder_lines(d.receipt.id, flipped.clone(), &fx.actor)
        .await
        .unwrap()
    else {
        panic!("không đổi được thứ tự dòng");
    };
    assert_eq!(
        moved
            .lines
            .iter()
            .map(|l| (l.line_no, l.id))
            .collect::<Vec<_>>(),
        (1..).zip(flipped).collect::<Vec<_>>()
    );
    assert!(matches!(
        fx.repo
            .reorder_lines(d.receipt.id, vec![ids[0]], &fx.actor)
            .await
            .unwrap(),
        GrWrite::LinesChanged
    ));
    fx.repo
        .reorder_lines(d.receipt.id, ids, &fx.actor)
        .await
        .unwrap();

    let gly_line = d.lines[0].id;
    let expiry = PartialDate::parse("2028-06").unwrap();
    done(
        fx.update_line(
            d.receipt.id,
            gly_line,
            GrLinePatch {
                received_qty: Some(dec("60")),
                invoice_qty: Some(dec("60")),
                vendor_lot: Some(Some(VendorLotInput::New(NewReceiptVendorLot {
                    vendor_lot_code: "NCC-01".into(),
                    coa_name: None,
                    manufacturer: None,
                    mfg: None,
                    expiry: Some(expiry),
                    origin: None,
                }))),
                ..Default::default()
            },
        )
        .await,
    );
    done(
        fx.update(
            d.receipt.id,
            GoodsReceiptPatch {
                extra_cost: Some(dec("300000")),
                ..Default::default()
            },
        )
        .await,
    );

    let p = done(fx.post(d.receipt.id).await);
    assert_eq!(p.receipt.status, StockDocStatus::Posted);
    let allocated: Vec<_> = p
        .lines
        .iter()
        .map(|l| l.allocated_cost.normalize())
        .collect();
    assert_eq!(allocated, [dec("180000"), dec("120000")]);
    let (gly_lot, chai_lot) = (
        p.lines[0].lot.clone().unwrap(),
        p.lines[1].lot.clone().unwrap(),
    );
    assert_eq!(gly_lot.status, LotStatus::Quarantine);
    assert_eq!(gly_lot.unit_cost_vnd.normalize(), dec("53000"));
    assert_eq!(chai_lot.status, LotStatus::Released);
    assert_eq!(chai_lot.unit_cost_vnd.normalize(), dec("2120"));
    assert_eq!(
        notification_jobs(&fx.pool, p.receipt.id).await,
        ["LOT_QC_PENDING"]
    );
    let facts = PgNotificationRepo::new(fx.pool.clone())
        .facts(
            NotificationType::LotQcPending,
            NotificationEntity::GoodsReceipt,
            p.receipt.id,
        )
        .await
        .unwrap();
    let Some(NotificationFacts::LotQcPending { doc_number, lots }) = facts else {
        panic!("{facts:?}");
    };
    assert_eq!(doc_number, p.receipt.gr_number);
    let codes: Vec<_> = lots.iter().map(|l| l.lot_code.as_str()).collect();
    assert_eq!(codes, [gly_lot.lot_code.as_str()]);
    assert_eq!(lots[0].item_code, "GLY");
    assert!(gly_lot.lot_code.starts_with("LOT") && gly_lot.lot_code != chai_lot.lot_code);
    let vl = p.lines[0].vendor_lot.as_ref().unwrap();
    assert_eq!(
        (vl.vendor_lot_code.as_str(), vl.expiry),
        ("NCC-01", Some(expiry))
    );
    assert_eq!(vl.vendor.as_ref().map(|v| v.id), Some(fx.v1));
    let (released_by, qc_notes): (Option<Uuid>, Option<String>) =
        sqlx::query_as("SELECT released_by, qc_notes FROM lots WHERE id = $1")
            .bind(chai_lot.id)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert_eq!(released_by, Some(fx.user));
    assert!(qc_notes.unwrap().contains(&p.receipt.gr_number));
    let at: Vec<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT movement_at FROM inventory_movements WHERE movement_type = 'RECEIPT'",
    )
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(at, [p.receipt.received_at; 2]);
    assert_eq!(fx.balance(gly_lot.id, fx.tt).await, dec("60"));
    assert_eq!(fx.balance(chai_lot.id, fx.btt).await, dec("1000"));
    assert_eq!(
        fx.po_state(po).await,
        ("PARTIALLY_RECEIVED".into(), vec![dec("60"), dec("1000")])
    );
    let po_detail = PgPurchaseOrderRepo::new(fx.pool.clone())
        .find(po)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(po_detail.order.status, PoStatus::PartiallyReceived);
    assert_eq!(po_detail.receipts.len(), 1);
    assert_eq!(po_detail.receipts[0].gr_number, p.receipt.gr_number);

    let d2 = fx.draft(fx.prefill(fx.v1, vec![po], fx.k1)).await;
    assert_eq!(d2.lines.len(), 1);
    assert_eq!(d2.lines[0].received_qty.normalize(), dec("40"));
    let l = &done(
        fx.update_line(
            d2.receipt.id,
            d2.lines[0].id,
            GrLinePatch {
                received_qty: Some(dec("41")),
                ..Default::default()
            },
        )
        .await,
    )
    .lines[0];
    assert_eq!(
        (l.received_qty.normalize(), l.invoice_qty.normalize()),
        (dec("41"), dec("40"))
    );
    assert_eq!(l.line_amount.normalize(), dec("2000000"));
    let r = rejected(
        fx.update_line(
            d2.receipt.id,
            d2.lines[0].id,
            GrLinePatch {
                invoice_qty: Some(dec("41")),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(r, [(1, over(&po_number, 1, "40", "KG"))]);
    let r = rejected(
        fx.repo
            .add_line(
                d2.receipt.id,
                fx.po_line(po_lines[0], "1", fx.tt),
                &fx.actor,
            )
            .await
            .unwrap(),
    );
    assert_eq!(r, [(2, over(&po_number, 1, "0", "KG"))]);
    let p2 = done(fx.post(d2.receipt.id).await);
    assert_eq!(fx.po_state(po).await.0, "RECEIVED");
    let lot2 = p2.lines[0].lot.clone().unwrap();
    assert_eq!(fx.balance(lot2.id, fx.tt).await, dec("41"));
    assert_eq!(lot2.unit_cost_vnd.normalize(), dec("48780.487805"));
    assert_eq!(
        fx.create(fx.prefill(fx.v1, vec![po], fx.k1)).await,
        GrWrite::OrdersRejected(vec![(
            po_number.clone(),
            PoRejection::NotOpen(PoStatus::Received)
        )])
    );

    let c = done(fx.cancel(p.receipt.id).await);
    assert_eq!(c.receipt.status, StockDocStatus::Cancelled);
    assert_eq!(recall_jobs(&fx.pool, p.receipt.id).await, ["GOODS_RECEIPT"]);
    assert_eq!(
        fx.po_state(po).await,
        ("PARTIALLY_RECEIVED".into(), vec![dec("40"), dec("0")])
    );
    assert_eq!(fx.balance(gly_lot.id, fx.tt).await, Decimal::ZERO);
    done(fx.cancel(p2.receipt.id).await);
    assert_eq!(
        fx.po_state(po).await,
        ("CONFIRMED".into(), vec![dec("0"), dec("0")])
    );
    assert_eq!(
        fx.cancel(p2.receipt.id).await,
        GrWrite::WrongStatus(StockDocStatus::Cancelled)
    );
    assert_eq!(
        fx.count("SELECT count(*) FROM inventory_movements WHERE reverses_movement_id IS NOT NULL")
            .await,
        3
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn direct_receipt_checks_lines_invoice_and_currency(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let vl_v1: Uuid = sqlx::query_scalar(
        "INSERT INTO vendor_lots (item_id, vendor_id, vendor_lot_code) \
         VALUES ($1, $2, 'L-V1') RETURNING id",
    )
    .bind(fx.gly)
    .bind(fx.v1)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    let (_, _, po_lines) = fx
        .po(fx.v1, "VND", "1", "CONFIRMED", &[(fx.gly, fx.kg, "5", "1")])
        .await;
    let mut other_vendor_lot = fx.direct(fx.gly, fx.kg, "1", fx.tt, "1");
    other_vendor_lot.vendor_lot = Some(VendorLotInput::Existing(vl_v1));
    let no_vendor = |lines| NewGoodsReceipt {
        lines,
        ..fx.header(GrSourceType::Direct, None)
    };
    let r = rejected(
        fx.create(no_vendor(vec![
            fx.direct(fx.gly, fx.kg, "1", fx.a01, "1"),
            fx.direct(fx.chai, fx.pcs, "10", fx.p01, "1500"),
            fx.direct(fx.chai, fx.pcs, "1", fx.tt, "1"),
            fx.direct(fx.ro, fx.kg, "1", fx.a01, "1"),
            fx.direct(fx.gly, fx.kg, "1", fx.x01, "1"),
            fx.po_line(po_lines[0], "1", fx.tt),
            fx.direct(fx.gly, fx.l, "1", fx.tt, "1"),
            other_vendor_lot,
        ]))
        .await,
    );
    assert_eq!(
        r,
        [
            (1, GrLineRejection::BinTypeMismatch { requires_qc: true }),
            (3, GrLineRejection::BinZoneMismatch),
            (4, GrLineRejection::ItemUntracked),
            (5, GrLineRejection::BinInactive),
            (6, GrLineRejection::PoLineNotAllowed),
            (7, GrLineRejection::UomNotUsable),
            (8, GrLineRejection::VendorLotOtherVendor),
        ]
    );
    assert_eq!(fx.count("SELECT count(*) FROM goods_receipts").await, 0);
    let r = rejected(
        fx.create(NewGoodsReceipt {
            lines: vec![fx.direct(fx.chai, fx.pcs, "1", fx.p01, "1")],
            ..fx.header(GrSourceType::Direct, Some(fx.v2))
        })
        .await,
    );
    assert_eq!(r, [(1, GrLineRejection::ItemNotSupplied)]);

    let d = fx
        .draft(NewGoodsReceipt {
            currency: Some(Currency::Usd),
            exchange_rate: Some(dec("25000")),
            lines: vec![
                fx.direct(fx.chai, fx.pcs, "10", fx.p01, "1.5"),
                fx.direct(fx.gly, fx.g, "500", fx.tt, "0.02"),
            ],
            ..no_vendor(Vec::new())
        })
        .await;
    assert_eq!(d.lines[1].received_qty_base.normalize(), dec("0.5"));
    assert_eq!(fx.post(d.receipt.id).await, GrWrite::InvoiceRequired);
    done(
        fx.update(
            d.receipt.id,
            GoodsReceiptPatch {
                invoice_no: Some(Some("0001234".into())),
                invoice_date: Some(Some(chrono::Utc::now().date_naive())),
                ..Default::default()
            },
        )
        .await,
    );
    let p = done(fx.post(d.receipt.id).await);
    let costs: Vec<_> = p
        .lines
        .iter()
        .map(|l| l.lot.as_ref().unwrap().unit_cost_vnd.normalize())
        .collect();
    assert_eq!(costs, [dec("37500"), dec("500000")]);
    assert_eq!(p.receipt.total_amount_vnd.normalize(), dec("625000"));

    let extra = GoodsReceiptPatch {
        extra_cost: Some(dec("1")),
        ..Default::default()
    };
    assert_eq!(
        fx.update(d.receipt.id, extra).await,
        GrWrite::WrongStatus(StockDocStatus::Posted)
    );
    let err = fx
        .repo
        .update(
            d.receipt.id,
            GoodsReceiptPatch {
                invoice_no: Some(None),
                ..Default::default()
            },
            &fx.actor,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == CHK_GOODS_RECEIPTS_INVOICE),
        "{err:?}"
    );
    let notes = GoodsReceiptPatch {
        notes: Some(Some("đã đối chiếu".into())),
        ..Default::default()
    };
    assert_eq!(
        done(fx.update(d.receipt.id, notes).await)
            .receipt
            .notes
            .as_deref(),
        Some("đã đối chiếu")
    );

    let with_line = fx
        .draft(no_vendor(vec![
            fx.direct(fx.chai, fx.pcs, "1", fx.p01, "1"),
        ]))
        .await;
    let to_usd = || GoodsReceiptPatch {
        currency: Some(Currency::Usd),
        exchange_rate: Some(dec("25000")),
        ..Default::default()
    };
    assert_eq!(
        fx.update(with_line.receipt.id, to_usd()).await,
        GrWrite::CurrencyLocked
    );
    let empty = fx.draft(no_vendor(Vec::new())).await;
    let usd = done(fx.update(empty.receipt.id, to_usd()).await);
    assert_eq!(usd.receipt.currency, Currency::Usd);
    let vnd = done(
        fx.update(
            empty.receipt.id,
            GoodsReceiptPatch {
                currency: Some(Currency::Vnd),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(vnd.receipt.exchange_rate, Decimal::ONE);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn vendor_lot_declared_with_a_line_is_reused_split_by_dates_or_conflicts(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let line = |code: &str, expiry: Option<&str>, manufacturer: Option<&str>| {
        let mut l = fx.direct(fx.gly, fx.kg, "1", fx.tt, "1");
        l.vendor_lot = Some(VendorLotInput::New(NewReceiptVendorLot {
            vendor_lot_code: code.into(),
            coa_name: None,
            manufacturer: manufacturer.map(Into::into),
            mfg: None,
            expiry: expiry.map(|e| PartialDate::parse(e).unwrap()),
            origin: None,
        }));
        l
    };
    let direct = |lines| NewGoodsReceipt {
        lines,
        ..fx.header(GrSourceType::Direct, Some(fx.v1))
    };
    let d = fx
        .draft(direct(vec![
            line("B-1", Some("2028-01"), None),
            line("B-1", None, None),
            line("B-1", Some("2029-01"), None),
        ]))
        .await;
    let ids: Vec<_> = d
        .lines
        .iter()
        .map(|l| l.vendor_lot.as_ref().unwrap().id)
        .collect();
    assert_eq!(ids[0], ids[1]);
    assert_ne!(ids[0], ids[2]);
    assert_eq!(fx.count("SELECT count(*) FROM vendor_lots").await, 2);

    let again = fx
        .draft(direct(vec![line("B-1", Some("2029-01"), None)]))
        .await;
    assert_eq!(again.lines[0].vendor_lot.as_ref().unwrap().id, ids[2]);
    assert_eq!(fx.count("SELECT count(*) FROM vendor_lots").await, 2);

    let r = rejected(fx.create(direct(vec![line("B-1", None, None)])).await);
    assert_eq!(r, [(1, GrLineRejection::VendorLotAmbiguous)]);
    let r = rejected(
        fx.create(direct(vec![line("B-1", None, Some("BASF"))]))
            .await,
    );
    assert_eq!(r, [(1, GrLineRejection::VendorLotConflict)]);
    let r = rejected(
        fx.create(direct(vec![line("B-1", Some("2028-01"), Some("BASF"))]))
            .await,
    );
    assert_eq!(r, [(1, GrLineRejection::VendorLotConflict)]);
    assert_eq!(fx.count("SELECT count(*) FROM vendor_lots").await, 2);
    let chai_lot: Uuid = sqlx::query_scalar(
        "INSERT INTO vendor_lots (item_id, vendor_id, vendor_lot_code) \
         VALUES ($1, $2, 'C-1') RETURNING id",
    )
    .bind(fx.chai)
    .bind(fx.v1)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    let mut wrong_item = fx.direct(fx.gly, fx.kg, "1", fx.tt, "1");
    wrong_item.vendor_lot = Some(VendorLotInput::Existing(chai_lot));
    assert_eq!(
        rejected(fx.create(direct(vec![wrong_item])).await),
        [(1, GrLineRejection::VendorLotNotFound)]
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn coa_name_on_a_line_only_fills_a_vendor_lot_without_one(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let receive = async |code: &str, coa_name: Option<&str>| {
        let mut line = fx.direct(fx.gly, fx.kg, "1", fx.tt, "1");
        line.vendor_lot = Some(VendorLotInput::New(NewReceiptVendorLot {
            vendor_lot_code: code.into(),
            coa_name: coa_name.map(Into::into),
            manufacturer: None,
            mfg: None,
            expiry: None,
            origin: None,
        }));
        let d = fx
            .draft(NewGoodsReceipt {
                lines: vec![line],
                ..fx.header(GrSourceType::Direct, Some(fx.v1))
            })
            .await;
        let lot = d.lines[0].vendor_lot.as_ref().unwrap().id;
        let stored: Option<String> =
            sqlx::query_scalar("SELECT coa_name FROM vendor_lots WHERE id = $1")
                .bind(lot)
                .fetch_one(&fx.pool)
                .await
                .unwrap();
        (lot, stored)
    };

    let (lot, name) = receive("B-1", None).await;
    assert_eq!(name, None);
    assert_eq!(
        receive("B-1", Some("Glycerine USP")).await,
        (lot, Some("Glycerine USP".into()))
    );
    for later in [Some("Glycerin khác"), None] {
        assert_eq!(
            receive("B-1", later).await,
            (lot, Some("Glycerine USP".into()))
        );
    }
    let (other, name) = receive("B-2", Some("Glycerine 99%")).await;
    assert_ne!(other, lot);
    assert_eq!(name.as_deref(), Some("Glycerine 99%"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn lines_show_the_alias_and_the_names_used_by_the_vendor(pool: PgPool) {
    let fx = Fx::new(pool).await;
    sqlx::query("UPDATE items SET alias = 'Glycerol' WHERE id = $1")
        .bind(fx.gly)
        .execute(&fx.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO vendor_items (vendor_id, item_id, vendor_item_code, vendor_item_name) \
         VALUES ($1, $2, 'SUP-9', 'Glycerin USP') ON CONFLICT (vendor_id, item_id) \
         DO UPDATE SET vendor_item_code = 'SUP-9', vendor_item_name = 'Glycerin USP'",
    )
    .bind(fx.v1)
    .bind(fx.gly)
    .execute(&fx.pool)
    .await
    .unwrap();
    for (vendor, code, name) in [
        (Some(fx.v1), Some("SUP-9"), Some("Glycerin USP")),
        (None, None, None),
    ] {
        let d = fx
            .draft(NewGoodsReceipt {
                seller_name: vendor.is_none().then(|| "Chợ Kim Biên".into()),
                lines: vec![fx.direct(fx.gly, fx.kg, "1", fx.tt, "1")],
                ..fx.header(GrSourceType::Direct, vendor)
            })
            .await;
        assert_eq!(d.lines.len(), 1);
        assert_eq!(d.lines[0].item.name, "Glycerol");
        assert_eq!(d.lines[0].vendor_item_code.as_deref(), code);
        assert_eq!(d.lines[0].vendor_item_name.as_deref(), name);
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn po_lines_must_belong_to_open_orders_of_the_same_vendor_and_currency(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let gly10 = [(fx.gly, fx.kg, "10", "100")];
    let (po_a, a_number, a) = fx.po(fx.v1, "VND", "1", "CONFIRMED", &gly10).await;
    let (_, b_number, b) = fx.po(fx.v2, "VND", "1", "CONFIRMED", &gly10).await;
    let (po_c, c_number, c) = fx.po(fx.v1, "USD", "25000", "CONFIRMED", &gly10).await;
    let (_, d_number, dr) = fx.po(fx.v1, "VND", "1", "DRAFT", &gly10).await;

    let r = rejected(
        fx.create(fx.po_receipt(
            fx.v1,
            vec![
                fx.po_line(a[0], "1", fx.tt),
                fx.po_line(b[0], "1", fx.tt),
                fx.po_line(c[0], "1", fx.tt),
                fx.po_line(dr[0], "1", fx.tt),
                fx.direct(fx.gly, fx.kg, "1", fx.tt, "1"),
                fx.po_line(Uuid::now_v7(), "1", fx.tt),
            ],
        ))
        .await,
    );
    let po = |po_number: &str, reason| GrLineRejection::Po {
        po_number: po_number.into(),
        reason,
    };
    assert_eq!(
        r,
        [
            (2, po(&b_number, PoRejection::OtherVendor)),
            (
                3,
                po(&c_number, PoRejection::CurrencyMismatch(Currency::Usd))
            ),
            (4, po(&d_number, PoRejection::NotOpen(PoStatus::Draft))),
            (5, GrLineRejection::PoLineRequired),
            (6, GrLineRejection::PoLineNotFound),
        ]
    );

    let po_b: Uuid = sqlx::query_scalar("SELECT po_id FROM purchase_order_lines WHERE id = $1")
        .bind(b[0])
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        fx.create(fx.prefill(fx.v1, vec![po_a, po_b], fx.k1)).await,
        GrWrite::OrdersRejected(vec![(b_number.clone(), PoRejection::OtherVendor)])
    );
    assert_eq!(
        fx.create(fx.prefill(fx.v1, vec![Uuid::now_v7()], fx.k1))
            .await,
        GrWrite::PoNotFound
    );
    assert_eq!(
        fx.create(fx.prefill(fx.v1, vec![po_a], fx.k2)).await,
        GrWrite::PrefillRejected(vec![(a_number.clone(), 1, GrLineRejection::NoReceivingBin)])
    );
    let tt2: Uuid = sqlx::query_scalar(
        "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
         SELECT zone_id, 'TT2', 'TT2', 'TEMPORARY' FROM storage_bins WHERE id = $1 RETURNING id",
    )
    .bind(fx.tt)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    let with_bins = |bins: Vec<Uuid>| {
        let mut r = fx.prefill(fx.v1, vec![po_a], fx.k1);
        r.prefill.as_mut().unwrap().receiving_bin_ids = bins;
        r
    };
    let chosen = fx.draft(with_bins(vec![tt2])).await;
    assert!(chosen.lines.iter().all(|l| l.bin.id == tt2));
    for bins in [vec![fx.a01], vec![fx.x01], vec![fx.tt, tt2]] {
        assert_eq!(
            fx.create(with_bins(bins)).await,
            GrWrite::ReceivingBinInvalid
        );
    }
    let usd = fx.draft(fx.prefill(fx.v1, vec![po_c], fx.k1)).await;
    assert_eq!(
        (usd.receipt.currency, usd.receipt.exchange_rate.normalize()),
        (Currency::Usd, dec("25000"))
    );

    let d = fx
        .draft(fx.po_receipt(fx.v1, vec![fx.po_line(a[0], "4", fx.tt)]))
        .await;
    assert_eq!(
        rejected(
            fx.update_line(
                d.receipt.id,
                d.lines[0].id,
                GrLinePatch {
                    uom_id: Some(fx.g),
                    ..Default::default()
                },
            )
            .await
        ),
        [(1, GrLineRejection::UomFixedByPo)]
    );
    let cancelled = PgPurchaseOrderRepo::new(fx.pool.clone())
        .cancel(po_a, fx.user, "đổi NCC".into(), &fx.actor)
        .await
        .unwrap();
    assert!(matches!(cancelled, PoWrite::Done(_)), "{cancelled:?}");
    assert_eq!(
        rejected(fx.post(d.receipt.id).await),
        [(1, po(&a_number, PoRejection::NotOpen(PoStatus::Cancelled)))]
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn cancel_is_blocked_once_stock_moved_or_bins_are_counting(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let p = fx
        .posted_direct(vec![fx.direct(fx.chai, fx.pcs, "10", fx.p01, "1")])
        .await;
    let lot = p.lines[0].lot.clone().unwrap();
    fx.issue(fx.chai, fx.pcs, lot.id, fx.p01, "3").await;
    match fx.cancel(p.receipt.id).await {
        GrWrite::Shortfall(short) => {
            assert_eq!(short.len(), 1);
            assert_eq!(short[0].item_code, "CHAI");
            assert_eq!(short[0].lot_code, lot.lot_code);
            assert_eq!(short[0].bin_path, "K1/BB/P01");
            assert_eq!(
                (short[0].needed_qty_base, short[0].available_qty_base),
                (dec("10"), dec("7"))
            );
        }
        other => panic!("cần Shortfall, nhận {other:?}"),
    }

    let p2 = fx
        .posted_direct(vec![fx.direct(fx.chai, fx.pcs, "5", fx.p01, "1")])
        .await;
    sqlx::query(
        "INSERT INTO stock_counts (count_number, location_id, status, started_at, started_by, \
         created_by) VALUES ('SC-T1', $1, 'COUNTING', now(), $2, $2)",
    )
    .bind(fx.k1)
    .bind(fx.user)
    .execute(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        fx.cancel(p2.receipt.id).await,
        GrWrite::BinsCounting(vec!["K1/BB/P01".into()])
    );
    let d = fx
        .draft(NewGoodsReceipt {
            invoice_no: Some("HD-2".into()),
            invoice_date: Some(chrono::Utc::now().date_naive()),
            lines: vec![fx.direct(fx.chai, fx.pcs, "1", fx.p01, "1")],
            ..fx.header(GrSourceType::Direct, Some(fx.v1))
        })
        .await;
    assert_eq!(
        rejected(fx.post(d.receipt.id).await),
        [(1, GrLineRejection::BinCounting)]
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn concurrent_posts_cannot_over_receive_a_po_line(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (po, po_number, lines) = fx
        .po(
            fx.v1,
            "VND",
            "1",
            "CONFIRMED",
            &[(fx.gly, fx.kg, "100", "1")],
        )
        .await;
    let a = fx
        .draft(fx.po_receipt(fx.v1, vec![fx.po_line(lines[0], "60", fx.tt)]))
        .await;
    let b = fx
        .draft(fx.po_receipt(fx.v1, vec![fx.po_line(lines[0], "60", fx.tt)]))
        .await;
    let (ra, rb) = tokio::join!(
        fx.repo.post(a.receipt.id, fx.user, &fx.actor),
        fx.repo.post(b.receipt.id, fx.user, &fx.actor)
    );
    let outcomes = [ra.unwrap(), rb.unwrap()];
    let done = outcomes
        .iter()
        .filter(|r| matches!(r, GrWrite::Done(_)))
        .count();
    assert_eq!(done, 1, "{outcomes:?}");
    assert!(
        outcomes
            .iter()
            .any(|r| r == &GrWrite::LinesRejected(vec![(1, over(&po_number, 1, "40", "KG"))])),
        "{outcomes:?}"
    );
    assert_eq!(
        fx.po_state(po).await,
        ("PARTIALLY_RECEIVED".into(), vec![dec("60")])
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn tolerance_allows_small_over_receipt_and_invoice_files_are_replaced(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let tolerant = PgGoodsReceiptRepo::new(fx.pool.clone(), 10);
    let (po, po_number, lines) = fx
        .po(
            fx.v1,
            "VND",
            "1",
            "CONFIRMED",
            &[(fx.gly, fx.kg, "100", "1")],
        )
        .await;
    let receipt = |qty| fx.po_receipt(fx.v1, vec![fx.po_line(lines[0], qty, fx.tt)]);
    assert_eq!(
        rejected(tolerant.create(receipt("111"), &fx.actor).await.unwrap()),
        [(1, over(&po_number, 1, "110", "KG"))]
    );
    let d = done(tolerant.create(receipt("110"), &fx.actor).await.unwrap());
    assert_eq!(
        rejected(fx.post(d.receipt.id).await),
        [(1, over(&po_number, 1, "100", "KG"))]
    );
    done(
        tolerant
            .post(d.receipt.id, fx.user, &fx.actor)
            .await
            .unwrap(),
    );
    assert_eq!(fx.po_state(po).await, ("RECEIVED".into(), vec![dec("110")]));

    let file = |name: &str| {
        let file_id = Uuid::now_v7();
        NewCoaFile {
            file_id,
            destination: format!("goods-receipts/{}/invoice", d.receipt.id),
            file_name: format!("{file_id}.pdf"),
            original_name: name.into(),
            mime_type: "application/pdf",
            size: 10,
        }
    };
    let first = file("hd-1.pdf");
    let attached = done(
        fx.repo
            .attach_invoice_file(d.receipt.id, first.clone(), fx.user)
            .await
            .unwrap(),
    );
    let f = attached.receipt.invoice_file.unwrap();
    assert_eq!(f.file_id, first.file_id);
    assert_eq!(f.key, format!("{}/{}", first.destination, first.file_name));
    let replaced = done(
        fx.repo
            .attach_invoice_file(d.receipt.id, file("hd-2.pdf"), fx.user)
            .await
            .unwrap(),
    );
    assert_eq!(
        replaced.receipt.invoice_file.unwrap().original_name,
        "hd-2.pdf"
    );
    let retired: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT deleted_at FROM files WHERE id = $1")
            .bind(first.file_id)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert!(retired.is_some());
    assert_eq!(
        fx.count("SELECT count(*) FROM outbox_events WHERE topic = 'storage.delete_private'")
            .await,
        1
    );
    let removed = done(
        fx.repo
            .remove_invoice_file(d.receipt.id, &fx.actor)
            .await
            .unwrap(),
    );
    assert!(removed.receipt.invoice_file.is_none());
    assert_eq!(
        fx.repo
            .remove_invoice_file(d.receipt.id, &fx.actor)
            .await
            .unwrap(),
        GrWrite::NoInvoiceFile
    );

    let draft = fx.draft(fx.header(GrSourceType::Direct, None)).await;
    let f3 = NewCoaFile {
        destination: format!("goods-receipts/{}/invoice", draft.receipt.id),
        ..file("hd-3.pdf")
    };
    done(
        fx.repo
            .attach_invoice_file(draft.receipt.id, f3, fx.user)
            .await
            .unwrap(),
    );
    done(fx.repo.delete(draft.receipt.id, &fx.actor).await.unwrap());
    assert_eq!(
        fx.count("SELECT count(*) FROM files WHERE deleted_at IS NOT NULL")
            .await,
        3
    );
    assert_eq!(fx.count("SELECT count(*) FROM goods_receipts").await, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn receipts_without_lots_awaiting_qc_do_not_notify(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (_, _, lines) = fx
        .po(
            fx.v1,
            "VND",
            "1",
            "CONFIRMED",
            &[(fx.chai, fx.pcs, "10", "1000")],
        )
        .await;
    let d = fx
        .draft(fx.po_receipt(fx.v1, vec![fx.po_line(lines[0], "10", fx.p01)]))
        .await;
    let p = done(fx.post(d.receipt.id).await);
    assert_eq!(p.lines[0].lot.as_ref().unwrap().status, LotStatus::Released);
    assert!(notification_jobs(&fx.pool, p.receipt.id).await.is_empty());
    let events: Vec<(Option<String>, String, Option<String>)> = sqlx::query_as(
        "SELECT from_status, to_status, notes FROM lot_status_events WHERE lot_id = $1",
    )
    .bind(p.lines[0].lot.as_ref().unwrap().id)
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        events,
        [(
            None,
            "RELEASED".to_owned(),
            Some(format!("Phiếu nhập {}", p.receipt.gr_number))
        )]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn posting_creates_packages_per_line_and_cancel_voids_them(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (_, _, lines) = fx
        .po(
            fx.v1,
            "VND",
            "1",
            "CONFIRMED",
            &[(fx.chai, fx.pcs, "12", "1000")],
        )
        .await;
    let mut line = fx.po_line(lines[0], "12", fx.p01);
    line.package_count = Some(4);
    let d = fx.draft(fx.po_receipt(fx.v1, vec![line])).await;
    let p = done(fx.post(d.receipt.id).await);
    let lot = p.lines[0].lot.as_ref().unwrap();
    let packages: Vec<(String, Decimal, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT package_code, qty_base, status, gr_line_id FROM packages \
         WHERE lot_id = $1 ORDER BY seq_no",
    )
    .bind(lot.id)
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        packages,
        (1..=4)
            .map(|i| (
                format!("{}-{i:03}", lot.lot_code),
                dec("3"),
                "ACTIVE".to_owned(),
                Some(p.lines[0].id)
            ))
            .collect::<Vec<_>>()
    );

    done(fx.cancel(p.receipt.id).await);
    let void: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT status, void_reason FROM packages WHERE lot_id = $1")
            .bind(lot.id)
            .fetch_all(&fx.pool)
            .await
            .unwrap();
    let reason = format!("Huỷ phiếu {}", p.receipt.gr_number);
    assert!(
        void.iter()
            .all(|(s, r)| s == "VOID" && r.as_deref() == Some(reason.as_str())),
        "{void:?}"
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn short_delivered_order_can_be_closed_and_reopened(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let orders = PgPurchaseOrderRepo::new(fx.pool.clone());
    let close = async |po: Uuid| {
        orders
            .close(po, fx.user, "NCC hết hàng".into(), &fx.actor)
            .await
            .unwrap()
    };
    let (po, po_number, lines) = fx
        .po(
            fx.v1,
            "VND",
            "1",
            "CONFIRMED",
            &[(fx.gly, fx.kg, "100", "1")],
        )
        .await;
    assert_eq!(close(po).await, PoWrite::WrongStatus(PoStatus::Confirmed));
    assert_eq!(close(Uuid::now_v7()).await, PoWrite::NotFound);

    let receipt = fx
        .draft(fx.po_receipt(fx.v1, vec![fx.po_line(lines[0], "60", fx.tt)]))
        .await;
    done(fx.post(receipt.receipt.id).await);
    let pending = fx
        .draft(fx.po_receipt(fx.v1, vec![fx.po_line(lines[0], "10", fx.tt)]))
        .await;
    assert_eq!(
        close(po).await,
        PoWrite::DraftReceipts(vec![pending.receipt.gr_number.clone()])
    );
    assert!(matches!(
        fx.repo.delete(pending.receipt.id, &fx.actor).await.unwrap(),
        GrWrite::Done(())
    ));

    let PoWrite::Done(closed) = close(po).await else {
        panic!("đóng phiếu");
    };
    assert_eq!(closed.order.status, PoStatus::Closed);
    assert_eq!(closed.order.close_reason.as_deref(), Some("NCC hết hàng"));
    assert_eq!(closed.order.closed_by.as_ref().map(|u| u.id), Some(fx.user));
    assert_eq!(close(po).await, PoWrite::WrongStatus(PoStatus::Closed));
    assert_eq!(
        rejected(
            fx.create(fx.po_receipt(fx.v1, vec![fx.po_line(lines[0], "10", fx.tt)]))
                .await
        ),
        [(
            1,
            GrLineRejection::Po {
                po_number: po_number.clone(),
                reason: PoRejection::NotOpen(PoStatus::Closed)
            }
        )]
    );
    assert_eq!(
        fx.create(fx.prefill(fx.v1, vec![po], fx.k1)).await,
        GrWrite::OrdersRejected(vec![(po_number, PoRejection::NotOpen(PoStatus::Closed))])
    );

    let PoWrite::Done(open) = orders.reopen(po, fx.user, &fx.actor).await.unwrap() else {
        panic!("mở lại phiếu");
    };
    assert_eq!(open.order.status, PoStatus::PartiallyReceived);
    assert!(open.order.closed_by.is_none() && open.order.close_reason.is_none());
    assert_eq!(
        orders.reopen(po, fx.user, &fx.actor).await.unwrap(),
        PoWrite::WrongStatus(PoStatus::PartiallyReceived)
    );

    assert!(matches!(close(po).await, PoWrite::Done(_)));
    done(fx.cancel(receipt.receipt.id).await);
    assert_eq!(fx.po_state(po).await, ("CLOSED".into(), vec![dec("0")]));
    let PoWrite::Done(open) = orders.reopen(po, fx.user, &fx.actor).await.unwrap() else {
        panic!("mở lại phiếu chưa nhận");
    };
    assert_eq!(open.order.status, PoStatus::Confirmed);
    let reason = Some("NCC hết hàng".to_owned());
    assert_eq!(
        trail(&open.events),
        [
            (DocumentAction::Close, reason.clone(), fx.user),
            (DocumentAction::Reopen, None, fx.user),
            (DocumentAction::Close, reason, fx.user),
            (DocumentAction::Reopen, None, fx.user),
        ]
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn receipt_lines_take_the_rate_of_their_own_order(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (po_a, _, _) = fx
        .po(
            fx.v1,
            "USD",
            "25000",
            "CONFIRMED",
            &[(fx.chai, fx.pcs, "10", "2")],
        )
        .await;
    let (po_b, _, _) = fx
        .po(
            fx.v1,
            "USD",
            "26000",
            "CONFIRMED",
            &[(fx.chai, fx.pcs, "5", "6")],
        )
        .await;
    let d = fx.draft(fx.prefill(fx.v1, vec![po_a, po_b], fx.k1)).await;
    let mut rates: Vec<_> = d
        .lines
        .iter()
        .map(|l| (l.line_amount.normalize(), l.exchange_rate.normalize()))
        .collect();
    rates.sort();
    assert_eq!(
        rates,
        [(dec("20"), dec("25000")), (dec("30"), dec("26000"))]
    );
    assert_eq!(d.receipt.total_amount_vnd.normalize(), dec("1280000"));

    let rate = |r: Decimal| GoodsReceiptPatch {
        exchange_rate: Some(r),
        ..Default::default()
    };
    assert_eq!(
        fx.update(d.receipt.id, rate(dec("27000"))).await,
        GrWrite::RateFromOrders
    );
    done(fx.update(d.receipt.id, rate(d.receipt.exchange_rate)).await);
    done(
        fx.update(
            d.receipt.id,
            GoodsReceiptPatch {
                extra_cost: Some(dec("10")),
                ..Default::default()
            },
        )
        .await,
    );
    let p = done(fx.post(d.receipt.id).await);
    let mut costs: Vec<_> = p
        .lines
        .iter()
        .map(|l| l.lot.as_ref().unwrap().unit_cost_vnd.normalize())
        .collect();
    costs.sort();
    assert_eq!(costs, [dec("60000"), dec("187200")]);
    assert_eq!(p.receipt.total_amount_vnd.normalize(), dec("1536000"));

    let direct = fx
        .draft(NewGoodsReceipt {
            currency: Some(Currency::Usd),
            exchange_rate: Some(dec("25000")),
            lines: vec![fx.direct(fx.chai, fx.pcs, "1", fx.p01, "2")],
            ..fx.header(GrSourceType::Direct, None)
        })
        .await;
    assert_eq!(direct.lines[0].exchange_rate.normalize(), dec("25000"));
    let synced = done(fx.update(direct.receipt.id, rate(dec("25500"))).await);
    assert_eq!(synced.lines[0].exchange_rate.normalize(), dec("25500"));
    assert_eq!(synced.receipt.total_amount_vnd.normalize(), dec("51000"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn delivery_notes_are_kept_per_line(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let (po_a, _, _) = fx
        .po(
            fx.v1,
            "VND",
            "1",
            "CONFIRMED",
            &[(fx.chai, fx.pcs, "10", "2")],
        )
        .await;
    let (po_b, _, _) = fx
        .po(
            fx.v1,
            "VND",
            "1",
            "CONFIRMED",
            &[(fx.chai, fx.pcs, "5", "6")],
        )
        .await;
    let d = fx
        .draft(NewGoodsReceipt {
            delivery_note_no: Some("PGH-A".into()),
            ..fx.prefill(fx.v1, vec![po_a, po_b], fx.k1)
        })
        .await;
    let notes = |d: &GoodsReceiptDetail| -> Vec<Option<String>> {
        d.lines.iter().map(|l| l.delivery_note_no.clone()).collect()
    };
    assert_eq!(notes(&d), [Some("PGH-A".into()), Some("PGH-A".into())]);
    assert_eq!(d.receipt.delivery_note_no.as_deref(), Some("PGH-A"));

    let d = done(
        fx.update_line(
            d.receipt.id,
            d.lines[1].id,
            GrLinePatch {
                delivery_note_no: Some(Some("PGH-B".into())),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(notes(&d), [Some("PGH-A".into()), Some("PGH-B".into())]);
    assert_eq!(d.receipt.delivery_note_no.as_deref(), Some("PGH-A, PGH-B"));

    let filter = |q: &str| GoodsReceiptFilter {
        q: Some(q.into()),
        status: None,
        source_type: None,
        vendor_id: None,
        po_id: None,
        item_id: None,
        date_from: None,
        date_to: None,
        sort: Vec::new(),
    };
    let page = PageRequest {
        page: 1,
        page_size: 10,
    };
    let found = fx.repo.list(&filter("pgh-b"), page).await.unwrap();
    assert_eq!(found.items.len(), 1);
    assert_eq!(found.items[0].id, d.receipt.id);

    let mut extra = fx.direct(fx.chai, fx.pcs, "1", fx.p01, "2");
    extra.delivery_note_no = Some("PGH-C".into());
    let direct = fx
        .draft(NewGoodsReceipt {
            delivery_note_no: Some("PGH-D".into()),
            lines: vec![extra, fx.direct(fx.chai, fx.pcs, "1", fx.p01, "2")],
            ..fx.header(GrSourceType::Direct, None)
        })
        .await;
    assert_eq!(notes(&direct), [Some("PGH-C".into()), Some("PGH-D".into())]);
    let added = done(
        fx.repo
            .add_line(
                direct.receipt.id,
                fx.direct(fx.chai, fx.pcs, "1", fx.p01, "2"),
                &fx.actor,
            )
            .await
            .unwrap(),
    );
    assert_eq!(added.lines[2].delivery_note_no, None);
    assert_eq!(
        added.receipt.delivery_note_no.as_deref(),
        Some("PGH-C, PGH-D")
    );

    let all = done(
        fx.update(
            direct.receipt.id,
            GoodsReceiptPatch {
                delivery_note_no: Some(Some("PGH-X".into())),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(notes(&all), vec![Some("PGH-X".to_owned()); 3]);
    assert_eq!(all.receipt.delivery_note_no.as_deref(), Some("PGH-X"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn vendor_lot_origin_is_kept_and_filled_in(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let line = |origin: Option<&str>| {
        let mut l = fx.direct(fx.gly, fx.kg, "1", fx.tt, "1");
        l.vendor_lot = Some(VendorLotInput::New(NewReceiptVendorLot {
            vendor_lot_code: "XX-1".into(),
            coa_name: None,
            manufacturer: None,
            mfg: None,
            expiry: None,
            origin: origin.map(Into::into),
        }));
        l
    };
    let direct = |lines| NewGoodsReceipt {
        lines,
        ..fx.header(GrSourceType::Direct, Some(fx.v1))
    };
    let origin = |d: &GoodsReceiptDetail, i: usize| {
        let vl = d.lines[i].vendor_lot.clone().unwrap();
        (vl.id, vl.origin)
    };
    let first = fx.draft(direct(vec![line(None)])).await;
    let (id, o) = origin(&first, 0);
    assert_eq!(o, None);

    let second = fx.draft(direct(vec![line(Some("Pháp"))])).await;
    assert_eq!(origin(&second, 0), (id, Some("Pháp".into())));

    let third = fx.draft(direct(vec![line(None)])).await;
    assert_eq!(origin(&third, 0), (id, Some("Pháp".into())));

    let r = rejected(fx.create(direct(vec![line(Some("Đức"))])).await);
    assert_eq!(r, [(1, GrLineRejection::VendorLotConflict)]);
}
