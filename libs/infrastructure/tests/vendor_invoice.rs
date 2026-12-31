use chrono::NaiveDate;
use domain::{
    entities::{
        currency::Currency,
        document_event::{DocumentAction, DocumentEventRecord},
        einvoice::{EInvoice, EInvoiceLine, EInvoiceLineKind, XmlIssue},
        goods_receipt::{GoodsReceiptDetail, GrSourceType},
        notification::{NotificationEntity, NotificationType},
        stock::{MovementType, StockDocKind, StockDocStatus},
        stock_adjustment::AdjustmentReason,
        vendor_invoice::{InvoiceLineType, InvoiceStatus, MatchIssue, MatchStatus},
    },
    pagination::PageRequest,
    repositories::{
        RepoError,
        goods_receipt::{
            GoodsReceiptRepo, GrLinePatch, GrLineTarget, GrWrite, NewGoodsReceipt, NewGrLine,
            PoPrefill,
        },
        item_price::{ItemPriceFilter, ItemPriceRepo},
        lot_cost::{LotCostFilter, LotCostRepo},
        notification::{NotificationDispatchRepo, NotificationFacts},
        stock::{NewCoaFile, StockQueryRepo, StockSummaryFilter},
        stock_adjustment::{
            AdjustmentWrite, NewAdjustmentLine, NewStockAdjustment, StockAdjustmentRepo,
        },
        stock_issue::{IssueWrite, StockIssueRepo},
        stock_transfer::{NewStockTransfer, NewTransferLine, StockTransferRepo, TransferWrite},
        vendor_invoice::{
            CHK_LOT_COST_ADJUSTMENTS_PERIOD_CLOSED, InvoiceFileKind, InvoiceLinePatch,
            InvoiceLineRejection, InvoiceLineTarget, InvoiceWrite, NewInvoiceLine,
            NewVendorInvoice, UninvoicedFilter, VendorInvoicePatch, VendorInvoiceRepo,
        },
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        purchasing::{item_price::PgItemPriceRepo, vendor_invoice::PgVendorInvoiceRepo},
        stock::{
            adjustment::PgStockAdjustmentRepo, issue::PgStockIssueRepo, lot_cost::PgLotCostRepo,
            query::PgStockQueryRepo, receipt::PgGoodsReceiptRepo, transfer::PgStockTransferRepo,
        },
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 100,
};

async fn id(pool: &PgPool, sql: &str) -> Uuid {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(pool)
        .await
        .unwrap()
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

struct Fx {
    pool: PgPool,
    repo: PgVendorInvoiceRepo,
    receipts: PgGoodsReceiptRepo,
    creator: Uuid,
    approver: Uuid,
    kg: Uuid,
    pcs: Uuid,
    gly: Uuid,
    chai: Uuid,
    v1: Uuid,
    v2: Uuid,
    k1: Uuid,
    tt: Uuid,
    btt: Uuid,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        Self::with_gr_tolerance(pool, 0).await
    }

    async fn with_gr_tolerance(pool: PgPool, over_receipt_pct: u32) -> Self {
        sync_system(&pool).await.unwrap();
        let creator = id(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('ketoan@test.vn', 'ketoan', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let approver = id(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('ktt@test.vn', 'ktt', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let kg = id(&pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let pcs = id(&pool, "SELECT id FROM uoms WHERE code = 'PCS'").await;
        let item = |code: &'static str, item_type: &'static str, base: Uuid, qc: bool| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                     requires_qc) VALUES ($1, $1, $2, $3, $4, $4) RETURNING id",
                )
                .bind(code)
                .bind(item_type)
                .bind(base)
                .bind(qc)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let gly = item("GLY", "RAW_MATERIAL", kg, true).await;
        let chai = item("CHAI", "PACKAGING", pcs, false).await;
        let v1 = id(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V1', 'NCC 1') RETURNING id",
        )
        .await;
        let v2 = id(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V2', 'NCC 2') RETURNING id",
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
        let k1 = id(
            &pool,
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
        )
        .await;
        let mut bins = Vec::new();
        for (zone, zone_type, bin) in [("NL", "RAW_MATERIAL", "TT"), ("BB", "PACKAGING", "BTT")] {
            let z: Uuid = sqlx::query_scalar(
                "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                 VALUES ($1, $2, $2, $3) RETURNING id",
            )
            .bind(k1)
            .bind(zone)
            .bind(zone_type)
            .fetch_one(&pool)
            .await
            .unwrap();
            bins.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                     VALUES ($1, $2, $2, 'TEMPORARY') RETURNING id",
                )
                .bind(z)
                .bind(bin)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        Self {
            repo: PgVendorInvoiceRepo::new(pool.clone(), 0, 0),
            receipts: PgGoodsReceiptRepo::new(pool.clone(), over_receipt_pct),
            pool,
            creator,
            approver,
            kg,
            pcs,
            gly,
            chai,
            v1,
            v2,
            k1,
            tt: bins[0],
            btt: bins[1],
        }
    }

    fn actor(&self) -> String {
        self.creator.to_string()
    }

    async fn po(
        &self,
        vendor: Uuid,
        currency: &str,
        rate: &str,
        lines: &[(Uuid, Uuid, &str, &str, &str)],
    ) -> Uuid {
        let po: Uuid = sqlx::query_scalar(
            "INSERT INTO purchase_orders (po_number, vendor_id, status, order_date, currency, \
             exchange_rate, created_by, confirmed_by, confirmed_at) \
             VALUES ('PO-' || left(gen_random_uuid()::TEXT, 8), $1, 'CONFIRMED', CURRENT_DATE, \
                     $2, $3::NUMERIC, $4, $4, now()) RETURNING id",
        )
        .bind(vendor)
        .bind(currency)
        .bind(rate)
        .bind(self.creator)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        for (line_no, (item, uom, qty, price, vat)) in (1..).zip(lines) {
            sqlx::query(
                "INSERT INTO purchase_order_lines (po_id, line_no, item_id, uom_id, uom_code, \
                 uom_name, conversion_factor, ordered_qty, unit_price, vat_rate_pct) \
                 SELECT $1, $2, $3, u.id, u.code, u.name, 1, $5::NUMERIC, $6::NUMERIC, \
                        $7::NUMERIC FROM uoms u WHERE u.id = $4",
            )
            .bind(po)
            .bind(line_no)
            .bind(item)
            .bind(uom)
            .bind(qty)
            .bind(price)
            .bind(vat)
            .execute(&self.pool)
            .await
            .unwrap();
        }
        po
    }

    async fn gr_draft(&self, receipt: NewGoodsReceipt) -> GoodsReceiptDetail {
        match self.receipts.create(receipt, &self.actor()).await.unwrap() {
            GrWrite::Done(d) => d,
            other => panic!("tạo phiếu nhập: {other:?}"),
        }
    }

    async fn gr_post(&self, id: Uuid) -> GoodsReceiptDetail {
        match self
            .receipts
            .post(id, self.creator, &self.actor())
            .await
            .unwrap()
        {
            GrWrite::Done(d) => d,
            other => panic!("ghi sổ phiếu nhập: {other:?}"),
        }
    }

    fn gr_header(&self, vendor: Uuid) -> NewGoodsReceipt {
        NewGoodsReceipt {
            source_type: GrSourceType::PurchaseOrder,
            vendor_id: Some(vendor),
            seller_name: None,
            invoice_no: None,
            invoice_date: None,
            delivery_note_no: None,
            received_at: None,
            currency: None,
            exchange_rate: None,
            extra_cost: Decimal::ZERO,
            extra_cost_notes: None,
            notes: None,
            received_by: self.creator,
            prefill: None,
            lines: Vec::new(),
        }
    }

    async fn received(&self, vendor: Uuid, po: Uuid) -> GoodsReceiptDetail {
        let d = self
            .gr_draft(NewGoodsReceipt {
                prefill: Some(PoPrefill {
                    po_ids: vec![po],
                    location_id: self.k1,
                    receiving_bin_ids: Vec::new(),
                }),
                ..self.gr_header(vendor)
            })
            .await;
        self.gr_post(d.receipt.id).await
    }

    fn invoice(&self, vendor: Uuid, number: &str) -> NewVendorInvoice {
        NewVendorInvoice {
            vendor_id: vendor,
            series: Some("1C26TAA".into()),
            number: number.into(),
            invoice_date: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            received_date: None,
            due_date: None,
            currency: None,
            exchange_rate: None,
            notes: None,
            created_by: self.creator,
            prefill_gr_ids: Vec::new(),
            lines: Vec::new(),
        }
    }

    fn goods(gr_line: Uuid, qty: &str) -> NewInvoiceLine {
        NewInvoiceLine {
            target: InvoiceLineTarget::GrLine(gr_line),
            qty: dec(qty),
            unit_price: None,
            vat_rate_pct: None,
            notes: None,
        }
    }

    fn charge(line_type: InvoiceLineType, amount: &str) -> NewInvoiceLine {
        NewInvoiceLine {
            target: InvoiceLineTarget::Charge {
                line_type,
                description: "Phí".into(),
            },
            qty: Decimal::ONE,
            unit_price: Some(dec(amount)),
            vat_rate_pct: None,
            notes: None,
        }
    }

    async fn create(
        &self,
        inv: NewVendorInvoice,
    ) -> InvoiceWrite<domain::entities::vendor_invoice::VendorInvoiceDetail> {
        self.repo.create(inv, &self.actor()).await.unwrap()
    }

    async fn submit(
        &self,
        id: Uuid,
        user: Uuid,
        can_approve: bool,
    ) -> InvoiceWrite<domain::entities::vendor_invoice::VendorInvoiceDetail> {
        self.repo
            .submit(id, user, can_approve, &user.to_string())
            .await
            .unwrap()
    }

    async fn lot_cost(&self, lot: Uuid) -> Decimal {
        sqlx::query_scalar::<_, Decimal>("SELECT unit_cost_vnd FROM lots WHERE id = $1")
            .bind(lot)
            .fetch_one(&self.pool)
            .await
            .unwrap()
            .normalize()
    }

    async fn lot_value(&self, lot: Uuid) -> Decimal {
        sqlx::query_scalar::<_, Decimal>(
            "SELECT COALESCE(sum(value_vnd), 0) FROM inventory_movements WHERE lot_id = $1",
        )
        .bind(lot)
        .fetch_one(&self.pool)
        .await
        .unwrap()
        .normalize()
    }

    async fn issue(&self, item: Uuid, uom: Uuid, lot: Uuid, bin: Uuid, qty: &str) -> String {
        let (issue, number): (Uuid, String) = sqlx::query_as(
            "INSERT INTO stock_issues (issue_number, issue_type, created_by) \
             VALUES ('GI-' || left(gen_random_uuid()::TEXT, 8), 'QC_SAMPLE', $1) \
             RETURNING id, issue_number",
        )
        .bind(self.creator)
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
        .bind(self.creator)
        .execute(&self.pool)
        .await
        .unwrap();
        number
    }
}

fn done<T: std::fmt::Debug>(w: InvoiceWrite<T>) -> T {
    match w {
        InvoiceWrite::Done(v) => v,
        other => panic!("cần Done, nhận {other:?}"),
    }
}

fn rejected<T: std::fmt::Debug>(w: InvoiceWrite<T>) -> Vec<(i32, InvoiceLineRejection)> {
    match w {
        InvoiceWrite::LinesRejected(r) => r,
        other => panic!("cần LinesRejected, nhận {other:?}"),
    }
}

fn lot_of(gr: &GoodsReceiptDetail, item: Uuid) -> (Uuid, Uuid) {
    let line = gr.lines.iter().find(|l| l.item.id == item).unwrap();
    (line.id, line.lot.as_ref().unwrap().id)
}

type Trail = Vec<(DocumentAction, Option<String>, Uuid)>;

fn trail(events: &[DocumentEventRecord]) -> Trail {
    events
        .iter()
        .map(|e| (e.action, e.reason.clone(), e.created_by.id))
        .collect()
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn matched_invoice_allocates_freight_into_lot_costs_and_cancel_reverts(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let po = fx
        .po(
            fx.v1,
            "VND",
            "1",
            &[
                (fx.gly, fx.kg, "100", "10000", "8"),
                (fx.chai, fx.pcs, "100", "10000", "10"),
            ],
        )
        .await;
    let gr = fx.received(fx.v1, po).await;
    let (_, gly_lot) = lot_of(&gr, fx.gly);
    let (_, chai_lot) = lot_of(&gr, fx.chai);
    let issue_number = fx.issue(fx.gly, fx.kg, gly_lot, fx.tt, "30").await;

    let created = done(
        fx.create(NewVendorInvoice {
            prefill_gr_ids: vec![gr.receipt.id],
            ..fx.invoice(fx.v1, "0000123")
        })
        .await,
    );
    let inv = created.invoice.id;
    assert!(created.invoice.invoice_number.starts_with("VI"));
    assert_eq!(created.invoice.status, InvoiceStatus::Draft);
    assert_eq!(created.invoice.currency, Currency::Vnd);
    assert_eq!(created.lines.len(), 2);
    assert_eq!(created.lines[0].unit_price.normalize(), dec("10000"));
    assert_eq!(created.lines[0].vat_rate_pct.normalize(), dec("8"));
    assert_eq!(
        created.invoice.gr_numbers,
        vec![gr.receipt.gr_number.clone()]
    );
    done(
        fx.repo
            .add_line(
                inv,
                Fx::charge(InvoiceLineType::Freight, "200000"),
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    let d = done(
        fx.repo
            .add_line(
                inv,
                Fx::charge(InvoiceLineType::Other, "50000"),
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(d.invoice.subtotal.normalize(), dec("2250000"));

    let ids: Vec<Uuid> = d.lines.iter().map(|l| l.id).collect();
    let flipped: Vec<Uuid> = ids.iter().rev().copied().collect();
    let InvoiceWrite::Done(moved) = fx
        .repo
        .reorder_lines(inv, flipped.clone(), &fx.actor())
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
            .reorder_lines(inv, vec![ids[0]], &fx.actor())
            .await
            .unwrap(),
        InvoiceWrite::LinesChanged
    ));
    fx.repo.reorder_lines(inv, ids, &fx.actor()).await.unwrap();
    assert_eq!(d.invoice.tax_amount.normalize(), dec("180000"));

    let m = fx.repo.match_lines(inv).await.unwrap().unwrap();
    assert_eq!(m.lines.len(), 2);
    assert!(!m.is_blocked());
    assert_eq!(m.status(), MatchStatus::Matched);
    assert_eq!(
        m.lines[0].po_line.as_ref().unwrap().ordered_qty.normalize(),
        dec("100")
    );

    let posted = done(fx.submit(inv, fx.creator, false).await);
    assert_eq!(posted.invoice.status, InvoiceStatus::Posted);
    assert_eq!(posted.invoice.match_status, Some(MatchStatus::Matched));
    assert!(posted.invoice.approved_by.is_none());
    assert_eq!(fx.lot_cost(gly_lot).await, dec("11000"));
    assert_eq!(fx.lot_cost(chai_lot).await, dec("11000"));
    assert_eq!(fx.lot_value(gly_lot).await, dec("770000"));
    assert_eq!(fx.lot_value(chai_lot).await, dec("1100000"));
    let adj_rows: Vec<(Decimal, Decimal)> = sqlx::query_as(
        "SELECT qty_base, value_vnd FROM inventory_movements \
         WHERE lot_id = $1 AND movement_type = 'COST_ADJUSTMENT'",
    )
    .bind(gly_lot)
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(adj_rows.len(), 1);
    assert!(adj_rows[0].0.is_zero());
    assert_eq!(adj_rows[0].1.normalize(), dec("70000"));

    let costs = PgLotCostRepo::new(fx.pool.clone());
    let list = costs
        .list(
            &LotCostFilter {
                lot_id: Some(gly_lot),
                ..Default::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(list.total, 1);
    let a = &list.items[0];
    assert_eq!(
        (
            a.amount_vnd.normalize(),
            a.unit_cost_delta_vnd.normalize(),
            a.old_unit_cost_vnd.normalize(),
            a.new_unit_cost_vnd.normalize(),
        ),
        (dec("100000"), dec("1000"), dec("10000"), dec("11000"))
    );
    assert_eq!(
        (
            a.remaining_qty_base.normalize(),
            a.remaining_value_vnd.normalize(),
            a.consumed_qty_base.normalize(),
            a.consumed_value_vnd.normalize(),
        ),
        (dec("70"), dec("70000"), dec("30"), dec("30000"))
    );
    assert_eq!(a.invoice.invoice_number, posted.invoice.invoice_number);
    let detail = costs.find(a.id).await.unwrap().unwrap();
    assert_eq!(detail.consumption.len(), 1);
    let c = &detail.consumption[0];
    assert_eq!(c.document.kind, StockDocKind::Issue);
    assert_eq!(c.document.number, issue_number);
    assert_eq!(c.movement_type, MovementType::Issue);
    assert_eq!(
        (c.qty_base.normalize(), c.value_vnd.normalize()),
        (dec("30"), dec("30000"))
    );

    let today: NaiveDate =
        sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    let summary = PgStockQueryRepo::new(fx.pool.clone())
        .summary(
            &StockSummaryFilter {
                from: today,
                to: today,
                location_id: None,
                item_type: None,
                q: Some("GLY".into()),
            },
            PAGE,
        )
        .await
        .unwrap();
    let t = &summary.items[0].totals;
    assert_eq!(
        (
            t.in_value.normalize(),
            t.out_value.normalize(),
            t.adjust_value.normalize(),
            t.closing_qty.normalize(),
            t.closing_value.normalize(),
        ),
        (
            dec("1000000"),
            dec("300000"),
            dec("70000"),
            dec("70"),
            dec("770000")
        )
    );

    let open = fx
        .repo
        .uninvoiced(
            &UninvoicedFilter {
                vendor_id: Some(fx.v1),
                ..Default::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(open.total, 0);
    match fx
        .receipts
        .cancel(gr.receipt.id, fx.creator, "nhầm".into(), &fx.actor())
        .await
        .unwrap()
    {
        GrWrite::Invoiced(numbers) => {
            assert_eq!(numbers, vec![posted.invoice.invoice_number.clone()])
        }
        other => panic!("cần Invoiced, nhận {other:?}"),
    }
    assert!(matches!(
        fx.repo
            .update(
                inv,
                VendorInvoicePatch {
                    number: Some("999".into()),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
        InvoiceWrite::WrongStatus(InvoiceStatus::Posted)
    ));
    done(
        fx.repo
            .update(
                inv,
                VendorInvoicePatch {
                    notes: Some(Some("đã đối chiếu".into())),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
    );

    let cancelled = done(
        fx.repo
            .cancel(inv, fx.creator, "sai số hoá đơn".into(), &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(cancelled.invoice.status, InvoiceStatus::Cancelled);
    assert_eq!(recall_jobs(&fx.pool, inv).await, ["VENDOR_INVOICE"]);
    assert_eq!(fx.lot_cost(gly_lot).await, dec("10000"));
    assert_eq!(fx.lot_cost(chai_lot).await, dec("10000"));
    assert_eq!(fx.lot_value(gly_lot).await, dec("700000"));
    let all = costs
        .list(
            &LotCostFilter {
                invoice_id: Some(inv),
                ..Default::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(all.total, 4);
    assert_eq!(
        all.items
            .iter()
            .filter(|a| a.reverses_adjustment_id.is_some())
            .map(|a| a.unit_cost_delta_vnd.normalize())
            .collect::<Vec<_>>(),
        vec![dec("-1000"), dec("-1000")]
    );
    let open = fx
        .repo
        .uninvoiced(&UninvoicedFilter::default(), PAGE)
        .await
        .unwrap();
    assert_eq!(open.total, 2);
    assert!(matches!(
        fx.repo
            .cancel(inv, fx.creator, "lần 2".into(), &fx.actor())
            .await
            .unwrap(),
        InvoiceWrite::WrongStatus(InvoiceStatus::Cancelled)
    ));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn price_variance_waits_for_another_approver(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let po = fx
        .po(fx.v1, "VND", "1", &[(fx.gly, fx.kg, "100", "10000", "0")])
        .await;
    let gr = fx.received(fx.v1, po).await;
    let (gr_line, lot) = lot_of(&gr, fx.gly);
    let mut line = Fx::goods(gr_line, "100");
    line.unit_price = Some(dec("10500"));
    let inv = done(
        fx.create(NewVendorInvoice {
            lines: vec![line],
            ..fx.invoice(fx.v1, "0000456")
        })
        .await,
    )
    .invoice
    .id;
    let m = fx.repo.match_lines(inv).await.unwrap().unwrap();
    assert_eq!(m.status(), MatchStatus::Variance);
    assert!(!m.is_blocked());
    assert_eq!(
        m.lines[0].price_diff_pct.map(|p| p.normalize()),
        Some(dec("5"))
    );

    let pending = done(fx.submit(inv, fx.creator, true).await);
    assert_eq!(pending.invoice.status, InvoiceStatus::PendingApproval);
    assert_eq!(pending.invoice.match_status, Some(MatchStatus::Variance));
    assert_eq!(fx.lot_cost(lot).await, dec("10000"));
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT payload->>'type' FROM outbox_events \
         WHERE topic = 'notification.create' AND payload->>'entity_id' = $1::TEXT",
    )
    .bind(inv)
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(jobs, vec!["VENDOR_INVOICE_VARIANCE".to_owned()]);
    let facts = PgNotificationRepo::new(fx.pool.clone())
        .facts(
            NotificationType::VendorInvoiceVariance,
            NotificationEntity::VendorInvoice,
            inv,
        )
        .await
        .unwrap();
    match facts {
        Some(NotificationFacts::VendorInvoiceVariance(f)) => {
            assert_eq!(f.supplier_number, "1C26TAA-0000456");
            assert_eq!(f.vendor_code, "V1");
            assert_eq!(f.lines.len(), 1);
            assert_eq!(
                (
                    f.lines[0].gr_price.normalize(),
                    f.lines[0].invoice_price.normalize()
                ),
                (dec("10000"), dec("10500"))
            );
            assert!(f.lines[0].over_ordered.is_none());
        }
        other => panic!("{other:?}"),
    }

    assert!(matches!(
        fx.repo
            .update_line(
                inv,
                pending.lines[0].id,
                InvoiceLinePatch {
                    unit_price: Some(dec("10000")),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
        InvoiceWrite::WrongStatus(InvoiceStatus::PendingApproval)
    ));
    assert!(matches!(
        fx.repo.approve(inv, fx.creator, &fx.actor()).await.unwrap(),
        InvoiceWrite::SelfApproval
    ));

    let back = done(
        fx.repo
            .reject(inv, fx.approver, "xác nhận lại giá".into(), &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(back.invoice.status, InvoiceStatus::Draft);
    assert_eq!(back.invoice.match_status, None);
    assert_eq!(
        back.invoice.reject_reason.as_deref(),
        Some("xác nhận lại giá")
    );
    done(fx.submit(inv, fx.creator, false).await);
    let posted = done(
        fx.repo
            .approve(inv, fx.approver, &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(posted.invoice.status, InvoiceStatus::Posted);
    assert_eq!(posted.invoice.match_status, Some(MatchStatus::Variance));
    assert_eq!(posted.invoice.approved_by.map(|u| u.id), Some(fx.approver));
    assert_eq!(fx.lot_cost(lot).await, dec("10500"));
    assert_eq!(
        trail(&posted.events),
        [
            (DocumentAction::Submit, None, fx.creator),
            (
                DocumentAction::Reject,
                Some("xác nhận lại giá".into()),
                fx.approver
            ),
            (DocumentAction::Submit, None, fx.creator),
            (DocumentAction::Approve, None, fx.approver),
            (DocumentAction::Post, None, fx.approver),
        ]
    );
    assert_eq!(fx.lot_value(lot).await, dec("1050000"));
    assert!(
        PgNotificationRepo::new(fx.pool.clone())
            .facts(
                NotificationType::VendorInvoiceVariance,
                NotificationEntity::VendorInvoice,
                inv,
            )
            .await
            .unwrap()
            .is_none()
    );

    let po2 = fx
        .po(fx.v1, "VND", "1", &[(fx.chai, fx.pcs, "10", "1000", "0")])
        .await;
    let gr2 = fx.received(fx.v1, po2).await;
    let (gr2_line, lot2) = lot_of(&gr2, fx.chai);
    let mut line = Fx::goods(gr2_line, "10");
    line.unit_price = Some(dec("900"));
    let inv2 = done(
        fx.create(NewVendorInvoice {
            lines: vec![line],
            ..fx.invoice(fx.v1, "0000457")
        })
        .await,
    )
    .invoice
    .id;
    let posted = done(fx.submit(inv2, fx.approver, true).await);
    assert_eq!(posted.invoice.status, InvoiceStatus::Posted);
    assert_eq!(posted.invoice.approved_by.map(|u| u.id), Some(fx.approver));
    assert_eq!(fx.lot_cost(lot2).await, dec("900"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn hard_rules_reject_lines_and_block_over_invoicing(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let po = fx
        .po(fx.v1, "VND", "1", &[(fx.gly, fx.kg, "100", "10000", "0")])
        .await;
    let gr = fx.received(fx.v1, po).await;
    let (gr_line, _) = lot_of(&gr, fx.gly);
    let direct = fx
        .gr_draft(NewGoodsReceipt {
            source_type: GrSourceType::Direct,
            invoice_no: Some("HD-1".into()),
            invoice_date: Some(chrono::Utc::now().date_naive()),
            lines: vec![NewGrLine {
                target: GrLineTarget::Item {
                    item_id: fx.chai,
                    uom_id: fx.pcs,
                },
                received_qty: dec("5"),
                invoice_qty: None,
                storage_bin_id: fx.btt,
                vendor_lot: None,
                unit_cost: Some(dec("100")),
                package_count: None,
                notes: None,
                delivery_note_no: None,
                check: domain::entities::goods_receipt::ReceiptCheck::default(),
            }],
            ..fx.gr_header(fx.v1)
        })
        .await;
    let direct = fx.gr_post(direct.receipt.id).await;
    let po_v2 = fx
        .po(fx.v2, "VND", "1", &[(fx.gly, fx.kg, "10", "10000", "0")])
        .await;
    let gr_v2 = fx.received(fx.v2, po_v2).await;
    let po_chai = fx
        .po(fx.v1, "VND", "1", &[(fx.chai, fx.pcs, "10", "1000", "0")])
        .await;
    let draft = fx
        .gr_draft(NewGoodsReceipt {
            prefill: Some(PoPrefill {
                po_ids: vec![po_chai],
                location_id: fx.k1,
                receiving_bin_ids: Vec::new(),
            }),
            ..fx.gr_header(fx.v1)
        })
        .await;
    let r = rejected(
        fx.create(NewVendorInvoice {
            lines: vec![
                Fx::goods(direct.lines[0].id, "5"),
                Fx::goods(gr_v2.lines[0].id, "10"),
                Fx::goods(draft.lines[0].id, "10"),
                Fx::goods(Uuid::now_v7(), "1"),
                Fx::goods(gr_line, "100"),
                Fx::goods(gr_line, "1"),
            ],
            ..fx.invoice(fx.v1, "1")
        })
        .await,
    );
    assert_eq!(
        r,
        vec![
            (
                1,
                InvoiceLineRejection::NotFromPo {
                    gr_number: direct.receipt.gr_number.clone()
                }
            ),
            (
                2,
                InvoiceLineRejection::OtherVendor {
                    gr_number: gr_v2.receipt.gr_number.clone()
                }
            ),
            (
                3,
                InvoiceLineRejection::GrNotPosted {
                    gr_number: draft.receipt.gr_number.clone(),
                    status: StockDocStatus::Draft
                }
            ),
            (4, InvoiceLineRejection::GrLineNotFound),
            (
                6,
                InvoiceLineRejection::DuplicateGrLine {
                    gr_number: gr.receipt.gr_number.clone(),
                    line_no: 1
                }
            ),
        ]
    );
    let r = rejected(
        fx.create(NewVendorInvoice {
            prefill_gr_ids: vec![gr_v2.receipt.id],
            ..fx.invoice(fx.v1, "2")
        })
        .await,
    );
    assert_eq!(
        r,
        vec![(
            0,
            InvoiceLineRejection::OtherVendor {
                gr_number: gr_v2.receipt.gr_number.clone()
            }
        )]
    );

    let a = done(
        fx.create(NewVendorInvoice {
            lines: vec![Fx::goods(gr_line, "60")],
            ..fx.invoice(fx.v1, "A")
        })
        .await,
    );
    done(fx.submit(a.invoice.id, fx.creator, false).await);
    let r = rejected(
        fx.create(NewVendorInvoice {
            lines: vec![Fx::goods(gr_line, "50")],
            ..fx.invoice(fx.v1, "B")
        })
        .await,
    );
    assert_eq!(
        r,
        vec![(
            1,
            InvoiceLineRejection::OverInvoiced {
                gr_number: gr.receipt.gr_number.clone(),
                line_no: 1,
                remaining: dec("40"),
                uom_code: "KG".into(),
            }
        )]
    );
    let b = done(
        fx.create(NewVendorInvoice {
            lines: vec![Fx::goods(gr_line, "40")],
            ..fx.invoice(fx.v1, "B")
        })
        .await,
    );
    let c = done(
        fx.create(NewVendorInvoice {
            lines: vec![Fx::goods(gr_line, "40")],
            ..fx.invoice(fx.v1, "C")
        })
        .await,
    );
    assert!(matches!(
        fx.repo
            .create(fx.invoice(fx.v1, "C"), &fx.actor())
            .await,
        Err(RepoError::UniqueViolation(c)) if c == "uq_vendor_invoices_vendor_number"
    ));
    let uninvoiced = fx
        .repo
        .uninvoiced(
            &UninvoicedFilter {
                gr_id: Some(gr.receipt.id),
                ..Default::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(uninvoiced.items[0].remaining_qty.normalize(), dec("40"));
    done(fx.submit(b.invoice.id, fx.creator, false).await);
    match fx.submit(c.invoice.id, fx.creator, false).await {
        InvoiceWrite::MatchBlocked(m) => {
            assert_eq!(
                m.lines[0].issues,
                vec![
                    MatchIssue::OverInvoiced {
                        remaining: Decimal::ZERO
                    },
                    MatchIssue::QtyOverOrdered {
                        ordered_qty_base: dec("100"),
                        invoiced_qty_base: dec("140"),
                    },
                ]
            );
        }
        other => panic!("cần MatchBlocked, nhận {other:?}"),
    }
    assert!(matches!(
        fx.create(NewVendorInvoice {
            prefill_gr_ids: vec![gr.receipt.id],
            ..fx.invoice(fx.v1, "D")
        })
        .await,
        InvoiceWrite::NothingToInvoice
    ));
    let only_fee = done(
        fx.create(NewVendorInvoice {
            lines: vec![Fx::charge(InvoiceLineType::Freight, "1000")],
            ..fx.invoice(fx.v1, "E")
        })
        .await,
    );
    assert!(matches!(
        fx.submit(only_fee.invoice.id, fx.creator, false).await,
        InvoiceWrite::NoGoodsLines
    ));
    done(
        fx.repo
            .delete(only_fee.invoice.id, &fx.actor())
            .await
            .unwrap(),
    );
    assert!(matches!(
        fx.repo.delete(a.invoice.id, &fx.actor()).await.unwrap(),
        InvoiceWrite::WrongStatus(InvoiceStatus::Posted)
    ));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn invoicing_more_than_ordered_is_a_quantity_variance(pool: PgPool) {
    let fx = Fx::with_gr_tolerance(pool, 10).await;
    let po = fx
        .po(fx.v1, "VND", "1", &[(fx.chai, fx.pcs, "100", "1000", "0")])
        .await;
    let (po_line,): (Uuid,) =
        sqlx::query_as("SELECT id FROM purchase_order_lines WHERE po_id = $1")
            .bind(po)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    let gr = fx
        .gr_draft(NewGoodsReceipt {
            lines: vec![NewGrLine {
                target: GrLineTarget::PoLine(po_line),
                received_qty: dec("105"),
                invoice_qty: None,
                storage_bin_id: fx.btt,
                vendor_lot: None,
                unit_cost: None,
                package_count: None,
                notes: None,
                delivery_note_no: None,
                check: domain::entities::goods_receipt::ReceiptCheck::default(),
            }],
            ..fx.gr_header(fx.v1)
        })
        .await;
    let gr = fx.gr_post(gr.receipt.id).await;
    let inv = done(
        fx.create(NewVendorInvoice {
            prefill_gr_ids: vec![gr.receipt.id],
            ..fx.invoice(fx.v1, "Q1")
        })
        .await,
    );
    let m = fx.repo.match_lines(inv.invoice.id).await.unwrap().unwrap();
    assert_eq!(
        m.lines[0].issues,
        vec![MatchIssue::QtyOverOrdered {
            ordered_qty_base: dec("100"),
            invoiced_qty_base: dec("105"),
        }]
    );
    let pending = done(fx.submit(inv.invoice.id, fx.creator, false).await);
    assert_eq!(pending.invoice.status, InvoiceStatus::PendingApproval);
    let facts = PgNotificationRepo::new(fx.pool.clone())
        .facts(
            NotificationType::VendorInvoiceVariance,
            NotificationEntity::VendorInvoice,
            inv.invoice.id,
        )
        .await
        .unwrap();
    match facts {
        Some(NotificationFacts::VendorInvoiceVariance(f)) => {
            assert_eq!(
                f.lines[0]
                    .over_ordered
                    .map(|(o, i)| (o.normalize(), i.normalize())),
                Some((dec("100"), dec("105")))
            );
        }
        other => panic!("{other:?}"),
    }
    let loose = PgVendorInvoiceRepo::new(fx.pool.clone(), 0, 10);
    let m = loose.match_lines(inv.invoice.id).await.unwrap().unwrap();
    assert_eq!(m.status(), MatchStatus::Matched);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn usd_invoice_moves_exchange_difference_into_cost_and_respects_closed_periods(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let po = fx
        .po(fx.v1, "USD", "25000", &[(fx.gly, fx.kg, "10", "2", "0")])
        .await;
    let gr = fx.received(fx.v1, po).await;
    let (_, lot) = lot_of(&gr, fx.gly);
    assert_eq!(fx.lot_cost(lot).await, dec("50000"));
    assert!(matches!(
        fx.create(NewVendorInvoice {
            prefill_gr_ids: vec![gr.receipt.id],
            ..fx.invoice(fx.v1, "U1")
        })
        .await,
        InvoiceWrite::ExchangeRateRequired
    ));
    let inv = done(
        fx.create(NewVendorInvoice {
            prefill_gr_ids: vec![gr.receipt.id],
            exchange_rate: Some(dec("25500")),
            ..fx.invoice(fx.v1, "U1")
        })
        .await,
    );
    assert_eq!(inv.invoice.currency, Currency::Usd);
    assert!(matches!(
        fx.repo
            .update(
                inv.invoice.id,
                VendorInvoicePatch {
                    currency: Some(Currency::Vnd),
                    ..Default::default()
                },
                &fx.actor(),
            )
            .await
            .unwrap(),
        InvoiceWrite::CurrencyLocked
    ));
    let posted = done(fx.submit(inv.invoice.id, fx.creator, false).await);
    assert_eq!(posted.invoice.match_status, Some(MatchStatus::Matched));
    assert_eq!(posted.invoice.total_amount_vnd.normalize(), dec("510000"));
    assert_eq!(fx.lot_cost(lot).await, dec("51000"));
    assert_eq!(fx.lot_value(lot).await, dec("510000"));

    let po2 = fx
        .po(fx.v1, "VND", "1", &[(fx.chai, fx.pcs, "10", "1000", "0")])
        .await;
    let gr2 = fx.received(fx.v1, po2).await;
    let mut line = Fx::goods(gr2.lines[0].id, "10");
    line.unit_price = Some(dec("1100"));
    let inv2 = done(
        fx.create(NewVendorInvoice {
            lines: vec![line],
            ..fx.invoice(fx.v1, "U2")
        })
        .await,
    );
    sqlx::query(
        "INSERT INTO inventory_periods (period, status, closed_at, closed_by) \
         VALUES (date_trunc('month', now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE, 'CLOSED', \
                 now(), $1)",
    )
    .bind(fx.creator)
    .execute(&fx.pool)
    .await
    .unwrap();
    let err = fx
        .repo
        .submit(inv2.invoice.id, fx.approver, true, &fx.actor())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RepoError::CheckViolation(c) if c == CHK_LOT_COST_ADJUSTMENTS_PERIOD_CLOSED),
        "{err:?}"
    );
    let status: String = sqlx::query_scalar("SELECT status FROM vendor_invoices WHERE id = $1")
        .bind(inv2.invoice.id)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(status, "DRAFT");
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn concurrent_submits_cannot_over_invoice_a_receipt_line(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let po = fx
        .po(fx.v1, "VND", "1", &[(fx.gly, fx.kg, "100", "10000", "0")])
        .await;
    let gr = fx.received(fx.v1, po).await;
    let (gr_line, _) = lot_of(&gr, fx.gly);
    let mut ids = Vec::new();
    for number in ["X1", "X2"] {
        ids.push(
            done(
                fx.create(NewVendorInvoice {
                    lines: vec![Fx::goods(gr_line, "100")],
                    ..fx.invoice(fx.v1, number)
                })
                .await,
            )
            .invoice
            .id,
        );
    }
    let (a, b) = tokio::join!(
        fx.submit(ids[0], fx.creator, false),
        fx.submit(ids[1], fx.creator, false)
    );
    let outcomes = [a, b];
    assert_eq!(
        outcomes
            .iter()
            .filter(
                |w| matches!(w, InvoiceWrite::Done(d) if d.invoice.status == InvoiceStatus::Posted)
            )
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|w| matches!(w, InvoiceWrite::MatchBlocked(_)))
            .count(),
        1
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn cancelling_documents_after_cost_change_keeps_value_at_lot_cost(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let tt2 = id(
        &fx.pool,
        "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
         SELECT zone_id, 'TT2', 'TT2', 'TEMPORARY' FROM storage_bins WHERE code = 'TT' \
         RETURNING id",
    )
    .await;
    let po = fx
        .po(fx.v1, "VND", "1", &[(fx.gly, fx.kg, "100", "10", "0")])
        .await;
    let gr = fx.received(fx.v1, po).await;
    let (_, lot) = lot_of(&gr, fx.gly);
    let bin_value = async |bin: Uuid| -> Decimal {
        sqlx::query_scalar::<_, Decimal>(
            "SELECT COALESCE(sum(value_vnd), 0) FROM inventory_movements \
             WHERE lot_id = $1 AND storage_bin_id = $2",
        )
        .bind(lot)
        .bind(bin)
        .fetch_one(&fx.pool)
        .await
        .unwrap()
        .normalize()
    };

    let issue_number = fx.issue(fx.gly, fx.kg, lot, fx.tt, "40").await;
    let issue: Uuid = sqlx::query_scalar(
        "UPDATE stock_issues SET status = 'POSTED', posted_by = created_by, posted_at = now() \
         WHERE issue_number = $1 RETURNING id",
    )
    .bind(&issue_number)
    .fetch_one(&fx.pool)
    .await
    .unwrap();

    let transfers = PgStockTransferRepo::new(fx.pool.clone());
    let transfer = match transfers
        .create(
            NewStockTransfer {
                transferred_at: None,
                reason: None,
                notes: None,
                created_by: fx.creator,
                lines: vec![NewTransferLine {
                    lot_id: lot,
                    from_bin_id: fx.tt,
                    to_bin_id: tt2,
                    uom_id: None,
                    qty: dec("20"),
                    notes: None,
                }],
            },
            &fx.actor(),
        )
        .await
        .unwrap()
    {
        TransferWrite::Done(d) => d.transfer.id,
        other => panic!("{other:?}"),
    };
    assert!(matches!(
        transfers
            .post(transfer, fx.creator, &fx.actor())
            .await
            .unwrap(),
        TransferWrite::Done(_)
    ));

    let adjustments = PgStockAdjustmentRepo::new(fx.pool.clone());
    let adjustment = match adjustments
        .create(
            NewStockAdjustment {
                adjusted_at: None,
                reason_code: AdjustmentReason::Damage,
                reason: None,
                notes: None,
                created_by: fx.creator,
                lines: vec![NewAdjustmentLine {
                    lot_id: lot,
                    storage_bin_id: fx.tt,
                    qty_delta_base: dec("-5"),
                    notes: None,
                }],
            },
            &fx.actor(),
        )
        .await
        .unwrap()
    {
        AdjustmentWrite::Done(d) => d.adjustment.id,
        other => panic!("{other:?}"),
    };
    assert!(matches!(
        adjustments
            .post(adjustment, fx.creator, &fx.actor())
            .await
            .unwrap(),
        AdjustmentWrite::Done(_)
    ));

    let inv = done(
        fx.create(NewVendorInvoice {
            prefill_gr_ids: vec![gr.receipt.id],
            ..fx.invoice(fx.v1, "0000456")
        })
        .await,
    )
    .invoice
    .id;
    done(
        fx.repo
            .add_line(
                inv,
                Fx::charge(InvoiceLineType::Freight, "100"),
                &fx.actor(),
            )
            .await
            .unwrap(),
    );
    done(fx.submit(inv, fx.creator, false).await);
    assert_eq!(fx.lot_cost(lot).await, dec("11"));
    assert_eq!(fx.lot_value(lot).await, dec("605"));

    let issues = PgStockIssueRepo::new(fx.pool.clone());
    assert!(matches!(
        issues
            .cancel(issue, fx.creator, "nhầm".into(), &fx.actor())
            .await
            .unwrap(),
        IssueWrite::Done(_)
    ));
    assert_eq!(fx.lot_value(lot).await, dec("1045"));

    assert!(matches!(
        transfers
            .cancel(transfer, fx.creator, "nhầm".into(), &fx.actor())
            .await
            .unwrap(),
        TransferWrite::Done(_)
    ));
    assert_eq!(bin_value(tt2).await, dec("0"));
    assert_eq!(bin_value(fx.tt).await, dec("1045"));

    done(
        fx.repo
            .cancel(inv, fx.creator, "sai".into(), &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(fx.lot_value(lot).await, dec("950"));
    assert!(matches!(
        adjustments
            .cancel(adjustment, fx.creator, "nhầm".into(), &fx.actor())
            .await
            .unwrap(),
        AdjustmentWrite::Done(_)
    ));
    assert_eq!(fx.lot_value(lot).await, dec("1000"));

    let corrections: Vec<(String, Decimal)> = sqlx::query_as(
        "SELECT CASE WHEN issue_line_id IS NOT NULL THEN 'ISSUE' ELSE 'TRANSFER' END, value_vnd \
         FROM inventory_movements WHERE corrects_movement_id IS NOT NULL ORDER BY value_vnd, 1",
    )
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        corrections
            .iter()
            .map(|(k, v)| (k.as_str(), v.normalize()))
            .collect::<Vec<_>>(),
        [
            ("TRANSFER", dec("-20")),
            ("TRANSFER", dec("20")),
            ("ISSUE", dec("40")),
        ]
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn receipt_price_edited_away_from_the_order_still_needs_approval(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let po = fx
        .po(fx.v1, "VND", "1", &[(fx.gly, fx.kg, "100", "10000", "0")])
        .await;
    let draft = fx
        .gr_draft(NewGoodsReceipt {
            prefill: Some(PoPrefill {
                po_ids: vec![po],
                location_id: fx.k1,
                receiving_bin_ids: Vec::new(),
            }),
            ..fx.gr_header(fx.v1)
        })
        .await;
    let edited = fx
        .receipts
        .update_line(
            draft.receipt.id,
            draft.lines[0].id,
            GrLinePatch {
                unit_cost: Some(dec("10500")),
                ..Default::default()
            },
            &fx.actor(),
        )
        .await
        .unwrap();
    let GrWrite::Done(edited) = edited else {
        panic!("{edited:?}");
    };
    let po_line = edited.lines[0].po_line.as_ref().unwrap();
    assert_eq!(po_line.unit_price.normalize(), dec("10000"));
    let gr = fx.gr_post(draft.receipt.id).await;

    let inv = done(
        fx.create(NewVendorInvoice {
            prefill_gr_ids: vec![gr.receipt.id],
            ..fx.invoice(fx.v1, "0000789")
        })
        .await,
    )
    .invoice
    .id;
    let m = fx.repo.match_lines(inv).await.unwrap().unwrap();
    assert_eq!(
        m.lines[0].issues,
        [MatchIssue::PoPriceVariance {
            po_price: dec("10000"),
            invoice_price: dec("10500"),
            diff_pct: Some(dec("5")),
        }]
    );
    assert_eq!(m.lines[0].price_diff_pct, Some(Decimal::ZERO));
    assert_eq!(m.lines[0].po_price_diff_pct, Some(dec("5")));
    assert_eq!(
        m.lines[0].gr_line.po_unit_price.map(|p| p.normalize()),
        Some(dec("10000"))
    );

    let pending = done(fx.submit(inv, fx.creator, true).await);
    assert_eq!(pending.invoice.status, InvoiceStatus::PendingApproval);
    let facts = PgNotificationRepo::new(fx.pool.clone())
        .facts(
            NotificationType::VendorInvoiceVariance,
            NotificationEntity::VendorInvoice,
            inv,
        )
        .await
        .unwrap();
    let Some(NotificationFacts::VendorInvoiceVariance(f)) = facts else {
        panic!("{facts:?}");
    };
    assert_eq!(f.lines.len(), 1);
    assert_eq!(
        f.lines[0].po_price.map(|p| p.normalize()),
        Some(dec("10000"))
    );

    let tolerant = PgVendorInvoiceRepo::new(fx.pool.clone(), 5, 0);
    let m = tolerant.match_lines(inv).await.unwrap().unwrap();
    assert_eq!(m.status(), MatchStatus::Matched);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn cancelled_invoice_frees_its_number_and_prices_follow_the_posted_invoice(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let po = fx
        .po(fx.v1, "VND", "1", &[(fx.gly, fx.kg, "144", "1", "8")])
        .await;
    let gr = fx.received(fx.v1, po).await;
    let (gr_line, lot) = lot_of(&gr, fx.gly);
    let prices = PgItemPriceRepo::new(fx.pool.clone());
    let last = || async {
        let rows = prices
            .list(
                &ItemPriceFilter {
                    priced_only: true,
                    ..Default::default()
                },
                PAGE,
            )
            .await
            .unwrap()
            .items;
        let row = rows.iter().find(|r| r.item.id == fx.gly).unwrap();
        (
            row.unit
                .price(row.last.as_ref().unwrap().price_base_vnd())
                .normalize(),
            row.unit
                .price(row.stats.as_ref().unwrap().vnd.avg)
                .normalize(),
        )
    };
    let priced = |qty: &str, price: &str| {
        let mut line = Fx::goods(gr_line, qty);
        line.unit_price = Some(dec(price));
        vec![line]
    };
    assert_eq!(last().await, (dec("1"), dec("1")));

    let wrong = done(
        fx.create(NewVendorInvoice {
            lines: priced("144", "1"),
            ..fx.invoice(fx.v1, "4321")
        })
        .await,
    )
    .invoice
    .id;
    done(fx.submit(wrong, fx.creator, false).await);
    assert!(matches!(
        fx.repo
            .create(fx.invoice(fx.v1, "4321"), &fx.actor())
            .await,
        Err(RepoError::UniqueViolation(c)) if c == "uq_vendor_invoices_vendor_number"
    ));
    done(
        fx.repo
            .cancel(wrong, fx.creator, "sai giá".into(), &fx.actor())
            .await
            .unwrap(),
    );

    let first = done(
        fx.create(NewVendorInvoice {
            lines: priced("44", "100"),
            ..fx.invoice(fx.v1, "4321")
        })
        .await,
    )
    .invoice
    .id;
    assert!(matches!(
        fx.repo
            .create(fx.invoice(fx.v1, "4321"), &fx.actor())
            .await,
        Err(RepoError::UniqueViolation(c)) if c == "uq_vendor_invoices_vendor_number"
    ));
    assert_eq!(last().await, (dec("1"), dec("1")));
    done(fx.submit(first, fx.approver, true).await);
    assert_eq!(last().await, (dec("100"), dec("100")));

    let second = done(
        fx.create(NewVendorInvoice {
            lines: priced("100", "244"),
            ..fx.invoice(fx.v1, "4322")
        })
        .await,
    )
    .invoice
    .id;
    done(fx.submit(second, fx.approver, true).await);
    assert_eq!(last().await, (dec("200"), dec("200")));
    assert_eq!(fx.lot_cost(lot).await, dec("200"));
}

fn e_invoice(total: &str) -> EInvoice {
    let line = |line_no, name: &str, qty: &str, price: &str| EInvoiceLine {
        line_no,
        kind: EInvoiceLineKind::Goods,
        code: None,
        name: Some(name.into()),
        uom: Some("KG".into()),
        qty: Some(dec(qty)),
        unit_price: Some(dec(price)),
        amount: Some(dec(qty) * dec(price)),
        vat_rate_pct: Some(dec("8")),
    };
    EInvoice {
        seller_tax_code: None,
        seller_name: None,
        series: None,
        number: "4321".into(),
        invoice_date: None,
        currency: Some("VND".into()),
        subtotal: None,
        tax_amount: None,
        total_amount: dec(total),
        lines: vec![
            line(1, "Hàng bên bán đặt tên khác", "10", "250000"),
            line(2, "Hàng khác", "20", "1000"),
        ],
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn xml_total_blocks_posting_until_prices_follow_the_xml(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let po = fx
        .po(fx.v1, "VND", "1", &[(fx.gly, fx.kg, "10", "1", "0")])
        .await;
    let gr = fx.received(fx.v1, po).await;
    let (gr_line, _) = lot_of(&gr, fx.gly);
    let detail = done(
        fx.create(NewVendorInvoice {
            lines: vec![Fx::goods(gr_line, "10")],
            ..fx.invoice(fx.v1, "4321")
        })
        .await,
    );
    let inv = detail.invoice.id;
    let line = detail.lines[0].id;
    assert_eq!(detail.xml_check, None);
    assert!(matches!(
        fx.repo
            .apply_xml(inv, vec![(line, 1)], &fx.actor())
            .await
            .unwrap(),
        InvoiceWrite::XmlNotRead
    ));

    let attach = |xml: Option<EInvoice>| {
        let file_id = Uuid::now_v7();
        fx.repo.attach_file(
            inv,
            InvoiceFileKind::Xml,
            NewCoaFile {
                file_id,
                destination: format!("vendor-invoices/{inv}/xml"),
                file_name: format!("{file_id}.xml"),
                original_name: "4321.xml".into(),
                mime_type: "application/xml",
                size: 10,
            },
            xml,
            fx.creator,
        )
    };
    let detail = done(attach(None).await.unwrap());
    assert!(detail.invoice.xml_file.is_some());
    assert_eq!(detail.xml_check, None);

    let detail = done(attach(Some(e_invoice("2700000"))).await.unwrap());
    let check = detail.xml_check.unwrap();
    assert!(check.is_blocked());
    assert_eq!(check.xml, e_invoice("2700000"));
    assert_eq!(check.suggestions, [(line, 1)]);
    assert!(check.issues.contains(&XmlIssue::LinePrice {
        line_no: 1,
        invoice: dec("1.0000"),
        xml: dec("250000")
    }));
    assert!(matches!(
        fx.submit(inv, fx.approver, true).await,
        InvoiceWrite::XmlMismatch(XmlIssue::Total { .. })
    ));
    assert!(matches!(
        fx.repo
            .apply_xml(inv, vec![(line, 7)], &fx.actor())
            .await
            .unwrap(),
        InvoiceWrite::XmlLinesUnusable(l) if l == [1]
    ));
    assert!(matches!(
        fx.repo
            .apply_xml(inv, vec![(Uuid::now_v7(), 1)], &fx.actor())
            .await
            .unwrap(),
        InvoiceWrite::LinesChanged
    ));

    let detail = done(
        fx.repo
            .apply_xml(inv, vec![(line, 1)], &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(detail.lines[0].unit_price, dec("250000"));
    assert_eq!(detail.lines[0].vat_rate_pct, dec("8"));
    assert_eq!(detail.invoice.total_amount, dec("2700000"));
    let check = detail.xml_check.unwrap();
    assert!(!check.is_blocked());
    assert_eq!(
        check.issues,
        [XmlIssue::XmlLineUnmatched { xml_line_no: 2 }]
    );

    let pending = done(fx.submit(inv, fx.creator, false).await);
    assert_eq!(pending.invoice.status, InvoiceStatus::PendingApproval);
    done(attach(Some(e_invoice("9999999"))).await.unwrap());
    assert!(matches!(
        fx.repo
            .approve(inv, fx.approver, &fx.actor())
            .await
            .unwrap(),
        InvoiceWrite::XmlMismatch(XmlIssue::Total { .. })
    ));
    let detail = done(
        fx.repo
            .remove_file(inv, InvoiceFileKind::Xml, &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(detail.xml_check, None);
    let posted = done(
        fx.repo
            .approve(inv, fx.approver, &fx.actor())
            .await
            .unwrap(),
    );
    assert_eq!(posted.invoice.status, InvoiceStatus::Posted);
}
