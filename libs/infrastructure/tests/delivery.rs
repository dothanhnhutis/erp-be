use chrono::NaiveDate;
use domain::{
    entities::{
        currency::Currency,
        delivery::{ConfirmOutcome, DeliveryReceipt, DeliveryStatus},
        inventory_period::PeriodMonth,
        notification::{NotificationEntity, NotificationType},
        sales_order::SalesOrderDetail,
        stock::LotStatus,
        stock_issue::{IssueType, StockIssueDetail},
    },
    pagination::PageRequest,
    repositories::{
        delivery::DeliveryRepo,
        notification::{NotificationDispatchRepo, NotificationFacts},
        sales::{NewSalesOrder, NewSoLine, SalesOrderRepo, SoWrite},
        stock_issue::{IssueWrite, NewIssueLine, NewStockIssue, StockIssueFilter, StockIssueRepo},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        sales::sales_order::PgSalesOrderRepo,
        stock::{delivery::PgDeliveryRepo, issue::PgStockIssueRepo, opening::PgStockOpeningRepo},
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn issue_done<T: std::fmt::Debug>(w: IssueWrite<T>) -> T {
    match w {
        IssueWrite::Done(v) => v,
        other => panic!("phiếu xuất: {other:?}"),
    }
}

struct Fx {
    pool: PgPool,
    orders: PgSalesOrderRepo,
    issues: PgStockIssueRepo,
    repo: PgDeliveryRepo,
    user: Uuid,
    actor: String,
    kg: Uuid,
    item: Uuid,
    customer: Uuid,
    shelf: Uuid,
    today: NaiveDate,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('kho@test.vn', 'thukho', 'ACTIVE', 'x') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let kg: Uuid = sqlx::query_scalar("SELECT id FROM uoms WHERE code = 'KG'")
            .fetch_one(&pool)
            .await
            .unwrap();
        let item: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc) \
             VALUES ('SERUM', 'Serum', 'RAW_MATERIAL', $1, FALSE, FALSE) RETURNING id",
        )
        .bind(kg)
        .fetch_one(&pool)
        .await
        .unwrap();
        let customer: Uuid = sqlx::query_scalar(
            "INSERT INTO customers (code, name, address, tax_code, phone) \
             VALUES ('KH01', 'Khách 1', '1 Lê Lợi', '0301', '0909') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let location: Uuid = sqlx::query_scalar(
            "INSERT INTO locations (code, name) VALUES ('K1', 'Kho chính') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let zone: Uuid = sqlx::query_scalar(
            "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
             VALUES ($1, 'NL', 'NL', 'RAW_MATERIAL') RETURNING id",
        )
        .bind(location)
        .fetch_one(&pool)
        .await
        .unwrap();
        let shelf: Uuid = sqlx::query_scalar(
            "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
             VALUES ($1, 'A01', 'A01', 'PRESERVATION') RETURNING id",
        )
        .bind(zone)
        .fetch_one(&pool)
        .await
        .unwrap();
        let today: NaiveDate =
            sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
                .fetch_one(&pool)
                .await
                .unwrap();
        let fx = Self {
            orders: PgSalesOrderRepo::new(pool.clone()),
            issues: PgStockIssueRepo::new(pool.clone()),
            repo: PgDeliveryRepo::new(pool.clone()),
            pool,
            actor: user.to_string(),
            user,
            kg,
            item,
            customer,
            shelf,
            today,
        };
        fx.opening().await;
        fx
    }

    async fn opening(&self) {
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let opening = NewStockOpening {
            opening_date: PeriodMonth::of(self.today).prev().first_day(),
            notes: None,
            created_by: self.user,
            lines: vec![NewOpeningLine {
                item_id: self.item,
                storage_bin_id: self.shelf,
                uom_id: self.kg,
                qty: dec("100"),
                lot_code: None,
                vendor_lot_id: None,
                lot_status: LotStatus::Released,
                unit_cost_vnd: dec("10000"),
                package_count: None,
                notes: None,
            }],
        };
        let OpeningWrite::Done(draft) = repo.create(opening, &self.actor).await.unwrap() else {
            panic!("tạo tồn đầu kỳ");
        };
        let OpeningWrite::Done(_) = repo
            .post(draft.opening.id, self.user, &self.actor)
            .await
            .unwrap()
        else {
            panic!("ghi sổ tồn đầu kỳ");
        };
    }

    async fn order(&self) -> SalesOrderDetail {
        let order = NewSalesOrder {
            customer_id: self.customer,
            customer_po_no: Some("PO-KH-9".into()),
            order_date: None,
            expected_delivery_date: None,
            ship_address: Some("Kho khách".into()),
            ship_contact: Some("Chị Lan".into()),
            ship_phone: Some("0911".into()),
            currency: Currency::Vnd,
            exchange_rate: Decimal::ONE,
            shipping_fee: Decimal::ZERO,
            discount_amount: Decimal::ZERO,
            notes: None,
            created_by: self.user,
            lines: vec![NewSoLine {
                item_id: self.item,
                uom_id: self.kg,
                ordered_qty: dec("10"),
                unit_price: dec("50000"),
                vat_rate_pct: dec("10"),
                notes: None,
            }],
        };
        let SoWrite::Done(d) = self.orders.create(order, &self.actor).await.unwrap() else {
            panic!("tạo đơn bán");
        };
        let SoWrite::Done(d) = self
            .orders
            .confirm(d.order.id, d.order.revision, self.user, &self.actor)
            .await
            .unwrap()
        else {
            panic!("xác nhận đơn bán");
        };
        d
    }

    async fn draft(&self, order: &SalesOrderDetail, qty: &str) -> StockIssueDetail {
        let issue = NewStockIssue {
            issue_type: IssueType::Sale,
            production_order_id: None,
            vendor_id: None,
            customer_id: Some(self.customer),
            sales_order_id: Some(order.order.id),
            ship_address: Some("Kho khách".into()),
            counterparty: None,
            issued_at: None,
            reason: None,
            notes: None,
            created_by: self.user,
            lines: vec![NewIssueLine {
                item_id: self.item,
                lot_id: None,
                storage_bin_id: None,
                location_id: None,
                uom_id: None,
                qty: dec(qty),
                material_id: None,
                sales_order_line_id: Some(order.lines[0].id),
                notes: None,
                substitute: None,
            }],
        };
        issue_done(self.issues.create(issue, &self.actor).await.unwrap())
    }

    async fn sold(&self, qty: &str) -> StockIssueDetail {
        let order = self.order().await;
        let draft = self.draft(&order, qty).await;
        issue_done(
            self.issues
                .post(draft.issue.id, self.user, &self.actor)
                .await
                .unwrap(),
        )
    }

    async fn token(&self, issue: Uuid) -> String {
        self.repo
            .note(issue)
            .await
            .unwrap()
            .unwrap()
            .confirmation
            .unwrap()
            .token
    }

    fn receipt(status: DeliveryStatus, note: Option<&str>) -> DeliveryReceipt {
        DeliveryReceipt {
            status,
            receiver_name: "Chị Lan".into(),
            receiver_phone: Some("0911".into()),
            note: note.map(Into::into),
            client_ip: Some("198.51.100.7".into()),
            user_agent: Some("test".into()),
        }
    }

    async fn filter(&self, status: DeliveryStatus) -> Vec<Uuid> {
        self.issues
            .list(
                &StockIssueFilter {
                    q: None,
                    status: None,
                    issue_type: None,
                    vendor_id: None,
                    production_order_id: None,
                    customer_id: None,
                    sales_order_id: None,
                    item_id: None,
                    lot_id: None,
                    location_id: None,
                    delivery_status: Some(status),
                    date_from: None,
                    date_to: None,
                    sort: Vec::new(),
                },
                PageRequest {
                    page: 1,
                    page_size: 50,
                },
            )
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|r| r.id)
            .collect()
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn posting_a_sale_creates_a_delivery_note_with_prices(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.order().await;
    let draft = fx.draft(&order, "3").await;
    let note = fx.repo.note(draft.issue.id).await.unwrap().unwrap();
    assert!(note.confirmation.is_none());

    let posted = issue_done(
        fx.issues
            .post(draft.issue.id, fx.user, &fx.actor)
            .await
            .unwrap(),
    );
    assert_eq!(
        posted.issue.delivery.as_ref().unwrap().status,
        DeliveryStatus::Pending
    );
    let note = fx.repo.note(posted.issue.id).await.unwrap().unwrap();
    let confirmation = note.confirmation.clone().unwrap();
    assert_eq!(confirmation.status, DeliveryStatus::Pending);
    assert_eq!(confirmation.token.len(), 64);
    assert_eq!(
        note.customer.as_ref().unwrap().tax_code.as_deref(),
        Some("0301")
    );
    let so = note.sales_order.as_ref().unwrap();
    assert_eq!(so.customer_po_no.as_deref(), Some("PO-KH-9"));
    assert_eq!(so.ship_contact.as_deref(), Some("Chị Lan"));
    assert_eq!(note.warehouses, ["Kho chính"]);
    assert_eq!(note.created_by, "thukho");
    assert_eq!(note.lines.len(), 1);
    let line = &note.lines[0];
    assert_eq!(line.uom_code, "KG");
    assert_eq!(line.qty, dec("3"));
    assert_eq!(line.unit_price.unwrap().normalize(), dec("50000"));
    assert_eq!(line.amount(), Some(dec("150000")));
    assert_eq!(line.vat_amount(), Some(dec("15000")));
    let totals = note.totals();
    assert_eq!(totals.qty, dec("3"));
    assert_eq!(totals.amount, dec("150000"));

    let by_token = fx
        .repo
        .by_token(&confirmation.token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_token.issue_id, posted.issue.id);
    assert!(fx.repo.by_token("khong-co").await.unwrap().is_none());

    assert_eq!(fx.filter(DeliveryStatus::Pending).await, [posted.issue.id]);
    assert!(fx.filter(DeliveryStatus::Received).await.is_empty());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn customer_confirms_once(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let issue = fx.sold("2").await;
    let token = fx.token(issue.issue.id).await;

    let ConfirmOutcome::Done(note) = fx
        .repo
        .confirm(&token, Fx::receipt(DeliveryStatus::Received, None))
        .await
        .unwrap()
    else {
        panic!("xác nhận nhận hàng");
    };
    let c = note.confirmation.unwrap();
    assert_eq!(c.status, DeliveryStatus::Received);
    assert_eq!(c.receiver_name.as_deref(), Some("Chị Lan"));
    assert!(c.confirmed_at.is_some());
    let ip: Option<String> =
        sqlx::query_scalar("SELECT client_ip FROM delivery_confirmations WHERE issue_id = $1")
            .bind(issue.issue.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(ip.as_deref(), Some("198.51.100.7"));

    assert_eq!(
        fx.repo
            .confirm(&token, Fx::receipt(DeliveryStatus::Problem, Some("Thiếu")))
            .await
            .unwrap(),
        ConfirmOutcome::AlreadyConfirmed
    );
    assert_eq!(
        fx.repo
            .confirm(&"0".repeat(64), Fx::receipt(DeliveryStatus::Received, None))
            .await
            .unwrap(),
        ConfirmOutcome::NotFound
    );
    assert_eq!(fx.filter(DeliveryStatus::Received).await, [issue.issue.id]);
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events WHERE topic = 'notification.create' \
         AND payload->>'type' = 'DELIVERY_PROBLEM'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(jobs, 0);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn reported_problem_notifies_sales(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let issue = fx.sold("2").await;
    let token = fx.token(issue.issue.id).await;
    let ConfirmOutcome::Done(_) = fx
        .repo
        .confirm(
            &token,
            Fx::receipt(DeliveryStatus::Problem, Some("Thiếu 1 kg")),
        )
        .await
        .unwrap()
    else {
        panic!("báo vấn đề");
    };
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT payload->>'entity_type' FROM outbox_events \
         WHERE topic = 'notification.create' AND payload->>'type' = 'DELIVERY_PROBLEM' \
         AND payload->>'entity_id' = $1::TEXT",
    )
    .bind(issue.issue.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(jobs, ["STOCK_ISSUE"]);

    let facts = PgNotificationRepo::new(pool.clone())
        .facts(
            NotificationType::DeliveryProblem,
            NotificationEntity::StockIssue,
            issue.issue.id,
        )
        .await
        .unwrap();
    let Some(NotificationFacts::DeliveryProblem(f)) = facts else {
        panic!("cần dữ kiện báo vấn đề, nhận {facts:?}");
    };
    assert_eq!(f.issue_number, issue.issue.issue_number);
    assert_eq!(f.customer.as_deref(), Some("KH01 – Khách 1"));
    assert_eq!(f.note, "Thiếu 1 kg");
    assert_eq!(f.receiver_phone.as_deref(), Some("0911"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn cancelled_issue_cannot_be_confirmed(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let issue = fx.sold("2").await;
    let token = fx.token(issue.issue.id).await;
    issue_done(
        fx.issues
            .cancel(issue.issue.id, fx.user, "Giao nhầm".into(), &fx.actor)
            .await
            .unwrap(),
    );
    assert_eq!(
        fx.repo
            .confirm(&token, Fx::receipt(DeliveryStatus::Received, None))
            .await
            .unwrap(),
        ConfirmOutcome::Cancelled
    );
    let note = fx.repo.by_token(&token).await.unwrap().unwrap();
    assert_eq!(
        note.status,
        domain::entities::stock::StockDocStatus::Cancelled
    );
}
