use chrono::NaiveDate;
use domain::{
    entities::{
        currency::Currency,
        document_event::{DocumentAction, DocumentEventRecord},
        sales_order::{SalesOrderDetail, SoStatus},
        stock::{LotStatus, StockDocStatus},
        stock_issue::{IssueType, StockIssueDetail},
    },
    repositories::{
        sales::{
            NewSalesOrder, NewSoLine, SalesOrderPatch, SalesOrderRepo, SoLineRejection, SoWrite,
        },
        stock_issue::{
            IssueLineRejection, IssueWrite, NewIssueLine, NewStockIssue, StockIssuePatch,
            StockIssueRepo,
        },
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
    },
};
use infrastructure::{
    repositories::{
        sales::sales_order::PgSalesOrderRepo,
        stock::{issue::PgStockIssueRepo, opening::PgStockOpeningRepo},
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn so_done<T: std::fmt::Debug>(w: SoWrite<T>) -> T {
    match w {
        SoWrite::Done(v) => v,
        other => panic!("đơn bán: {other:?}"),
    }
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
    user: Uuid,
    actor: String,
    kg: Uuid,
    serum: Uuid,
    cream: Uuid,
    customer: Uuid,
    other_customer: Uuid,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('ban@test.vn', 'ban', 'ACTIVE', 'x') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let kg: Uuid = sqlx::query_scalar("SELECT id FROM uoms WHERE code = 'KG'")
            .fetch_one(&pool)
            .await
            .unwrap();
        let mut items = Vec::new();
        for code in ["SERUM", "CREAM"] {
            items.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                     requires_qc) VALUES ($1, $1, 'RAW_MATERIAL', $2, FALSE, TRUE) RETURNING id",
                )
                .bind(code)
                .bind(kg)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let mut customers = Vec::new();
        for code in ["KH01", "KH02"] {
            customers.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO customers (code, name) VALUES ($1, $1) RETURNING id",
                )
                .bind(code)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let location: Uuid = sqlx::query_scalar(
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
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
        let bin: Uuid = sqlx::query_scalar(
            "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
             VALUES ($1, 'A01', 'A01', 'PRESERVATION') RETURNING id",
        )
        .bind(zone)
        .fetch_one(&pool)
        .await
        .unwrap();
        let fx = Self {
            orders: PgSalesOrderRepo::new(pool.clone()),
            issues: PgStockIssueRepo::new(pool.clone()),
            pool,
            user,
            actor: user.to_string(),
            kg,
            serum: items[0],
            cream: items[1],
            customer: customers[0],
            other_customer: customers[1],
        };
        fx.opening(bin).await;
        fx
    }

    async fn opening(&self, bin: Uuid) {
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let line = |item_id| NewOpeningLine {
            item_id,
            storage_bin_id: bin,
            uom_id: self.kg,
            qty: dec("100"),
            lot_code: None,
            vendor_lot_id: None,
            lot_status: LotStatus::Released,
            unit_cost_vnd: dec("10000"),
            package_count: None,
            notes: None,
        };
        let opening = NewStockOpening {
            opening_date: NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            notes: None,
            created_by: self.user,
            lines: vec![line(self.serum), line(self.cream)],
        };
        let OpeningWrite::Done(draft) = repo.create(opening, &self.actor).await.unwrap() else {
            panic!("tạo tồn đầu kỳ");
        };
        let posted = repo
            .post(draft.opening.id, self.user, &self.actor)
            .await
            .unwrap();
        assert!(matches!(posted, OpeningWrite::Done(_)));
    }

    async fn draft_order(&self, lines: &[(Uuid, &str)]) -> SalesOrderDetail {
        let order = NewSalesOrder {
            customer_id: self.customer,
            customer_po_no: None,
            order_date: None,
            expected_delivery_date: None,
            ship_address: Some("12 Lê Lợi".into()),
            ship_contact: None,
            ship_phone: None,
            currency: Currency::Vnd,
            exchange_rate: Decimal::ONE,
            shipping_fee: Decimal::ZERO,
            discount_amount: Decimal::ZERO,
            notes: None,
            created_by: self.user,
            lines: lines
                .iter()
                .map(|(item_id, qty)| NewSoLine {
                    item_id: *item_id,
                    uom_id: self.kg,
                    ordered_qty: dec(qty),
                    unit_price: dec("50000"),
                    vat_rate_pct: dec("10"),
                    notes: None,
                })
                .collect(),
        };
        so_done(self.orders.create(order, &self.actor).await.unwrap())
    }

    async fn confirmed(&self, lines: &[(Uuid, &str)]) -> SalesOrderDetail {
        let draft = self.draft_order(lines).await;
        so_done(
            self.orders
                .confirm(draft.order.id, draft.order.revision, self.user, &self.actor)
                .await
                .unwrap(),
        )
    }

    async fn order(&self, id: Uuid) -> SalesOrderDetail {
        self.orders.find(id).await.unwrap().unwrap()
    }

    fn line(&self, item_id: Uuid, so_line: Option<Uuid>, qty: &str) -> NewIssueLine {
        NewIssueLine {
            item_id,
            lot_id: None,
            storage_bin_id: None,
            location_id: None,
            uom_id: None,
            qty: dec(qty),
            material_id: None,
            sales_order_line_id: so_line,
            notes: None,
            substitute: None,
        }
    }

    async fn sale(
        &self,
        customer_id: Option<Uuid>,
        sales_order_id: Option<Uuid>,
        lines: Vec<NewIssueLine>,
    ) -> IssueWrite<StockIssueDetail> {
        let issue = NewStockIssue {
            issue_type: IssueType::Sale,
            production_order_id: None,
            vendor_id: None,
            customer_id,
            sales_order_id,
            ship_address: None,
            counterparty: None,
            issued_at: None,
            reason: None,
            notes: None,
            created_by: self.user,
            lines,
        };
        self.issues.create(issue, &self.actor).await.unwrap()
    }

    async fn delivery(&self, order: &SalesOrderDetail, qty: &str) -> StockIssueDetail {
        let l = &order.lines[0];
        let lines = vec![self.line(l.item.id, Some(l.id), qty)];
        issue_done(self.sale(None, Some(order.order.id), lines).await)
    }

    async fn post(&self, id: Uuid) -> IssueWrite<StockIssueDetail> {
        self.issues.post(id, self.user, &self.actor).await.unwrap()
    }

    async fn cancel(&self, id: Uuid) -> IssueWrite<StockIssueDetail> {
        self.issues
            .cancel(id, self.user, "nhầm".into(), &self.actor)
            .await
            .unwrap()
    }
}

type Trail = Vec<(DocumentAction, Option<String>, Uuid)>;

fn trail(events: &[DocumentEventRecord]) -> Trail {
    events
        .iter()
        .map(|e| (e.action, e.reason.clone(), e.created_by.id))
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn order_totals_follow_lines_and_stale_revisions_are_refused(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let draft = fx.draft_order(&[(fx.serum, "10"), (fx.cream, "2")]).await;
    let id = draft.order.id;
    assert!(draft.order.so_number.starts_with("SO"));
    assert_eq!(draft.order.status, SoStatus::Draft);
    assert_eq!(draft.order.subtotal, dec("600000"));
    assert_eq!(draft.order.tax_amount, dec("60000"));
    assert_eq!(draft.order.total_amount_vnd, dec("660000"));

    let ids: Vec<Uuid> = draft.lines.iter().map(|l| l.id).collect();
    let flipped: Vec<Uuid> = ids.iter().rev().copied().collect();
    let SoWrite::Done(moved) = fx
        .orders
        .reorder_lines(id, flipped.clone(), &fx.actor)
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
        fx.orders
            .reorder_lines(id, vec![ids[0]], &fx.actor)
            .await
            .unwrap(),
        SoWrite::LinesChanged
    ));
    fx.orders.reorder_lines(id, ids, &fx.actor).await.unwrap();

    so_done(
        fx.orders
            .delete_line(id, draft.lines[1].id, &fx.actor)
            .await
            .unwrap(),
    );
    let now = fx.order(id).await;
    assert_eq!(now.order.total_amount_vnd, dec("550000"));
    assert!(now.order.revision > draft.order.revision);

    let confirm = |revision| fx.orders.confirm(id, revision, fx.user, &fx.actor);
    assert_eq!(confirm(draft.order.revision).await.unwrap(), SoWrite::Stale);
    let confirmed = so_done(confirm(now.order.revision).await.unwrap());
    assert_eq!(confirmed.order.status, SoStatus::Confirmed);
    assert_eq!(
        confirm(confirmed.order.revision).await.unwrap(),
        SoWrite::WrongStatus(SoStatus::Confirmed)
    );

    let patch = SalesOrderPatch {
        shipping_fee: Some(dec("1000")),
        ..Default::default()
    };
    assert_eq!(
        fx.orders
            .update(id, confirmed.order.revision, patch, &fx.actor)
            .await
            .unwrap(),
        SoWrite::WrongStatus(SoStatus::Confirmed)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn confirm_needs_lines_active_customer_and_active_items(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let empty = fx.draft_order(&[]).await;
    let confirm = |o: &SalesOrderDetail| {
        fx.orders
            .confirm(o.order.id, o.order.revision, fx.user, &fx.actor)
    };
    assert_eq!(confirm(&empty).await.unwrap(), SoWrite::NoLines);

    let order = fx.draft_order(&[(fx.serum, "1")]).await;
    sqlx::query("UPDATE items SET is_active = FALSE WHERE id = $1")
        .bind(fx.serum)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        confirm(&order).await.unwrap(),
        SoWrite::LinesRejected(vec![(1, SoLineRejection::ItemInactive)])
    );
    sqlx::query("UPDATE customers SET is_active = FALSE WHERE id = $1")
        .bind(fx.customer)
        .execute(&fx.pool)
        .await
        .unwrap();
    assert_eq!(confirm(&order).await.unwrap(), SoWrite::CustomerInactive);
}

#[sqlx::test(migrations = "./migrations")]
async fn delivery_moves_the_order_forward_and_cancel_moves_it_back(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed(&[(fx.serum, "10")]).await;
    let id = order.order.id;

    let first = fx.delivery(&order, "4").await;
    assert_eq!(first.issue.customer.as_ref().unwrap().id, fx.customer);
    assert_eq!(first.issue.sales_order.as_ref().unwrap().id, id);
    assert_eq!(first.issue.ship_address.as_deref(), Some("12 Lê Lợi"));
    assert_eq!(first.lines[0].sales_order_line_id, Some(order.lines[0].id));
    assert_eq!(
        fx.order(id).await.lines[0].delivered_qty_base,
        Decimal::ZERO
    );

    issue_done(fx.post(first.issue.id).await);
    let now = fx.order(id).await;
    assert_eq!(now.order.status, SoStatus::PartiallyDelivered);
    assert_eq!(now.lines[0].remaining_qty_base(), dec("6"));

    let second = fx.delivery(&order, "6").await;
    issue_done(fx.post(second.issue.id).await);
    let now = fx.order(id).await;
    assert_eq!(now.order.status, SoStatus::Delivered);
    assert_eq!(now.issues.len(), 2);

    issue_done(fx.cancel(second.issue.id).await);
    assert_eq!(
        fx.order(id).await.order.status,
        SoStatus::PartiallyDelivered
    );
    issue_done(fx.cancel(first.issue.id).await);
    let now = fx.order(id).await;
    assert_eq!(now.order.status, SoStatus::Confirmed);
    assert_eq!(now.lines[0].delivered_qty_base, Decimal::ZERO);
}

#[sqlx::test(migrations = "./migrations")]
async fn delivery_never_exceeds_the_order(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed(&[(fx.serum, "10")]).await;
    let line = &order.lines[0];
    let split = vec![
        fx.line(fx.serum, Some(line.id), "6"),
        fx.line(fx.serum, Some(line.id), "5"),
    ];
    let over = issue_done(fx.sale(None, Some(order.order.id), split).await);
    let rejection = IssueLineRejection::OverDelivery {
        remaining: dec("10"),
    };
    assert_eq!(
        fx.post(over.issue.id).await,
        IssueWrite::LinesRejected(vec![(1, rejection.clone()), (2, rejection)])
    );

    let a = fx.delivery(&order, "7").await;
    let b = fx.delivery(&order, "7").await;
    let (ra, rb) = tokio::join!(fx.post(a.issue.id), fx.post(b.issue.id));
    let posted = [&ra, &rb]
        .iter()
        .filter(|r| matches!(r, IssueWrite::Done(_)))
        .count();
    let refused = [&ra, &rb]
        .iter()
        .filter(|r| {
            matches!(r, IssueWrite::LinesRejected(l)
                if l[0].1 == IssueLineRejection::OverDelivery { remaining: dec("3") })
        })
        .count();
    assert_eq!((posted, refused), (1, 1), "{ra:?} / {rb:?}");
    assert_eq!(
        fx.order(order.order.id).await.lines[0].delivered_qty_base,
        dec("7")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn delivery_lines_must_point_at_the_right_order_line(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed(&[(fx.serum, "10")]).await;
    let other = fx.confirmed(&[(fx.serum, "10")]).await;
    let so = Some(order.order.id);
    for (line, expected) in [
        (
            fx.line(fx.serum, None, "1"),
            IssueLineRejection::SalesLineRequired,
        ),
        (
            fx.line(fx.serum, Some(other.lines[0].id), "1"),
            IssueLineRejection::SalesLineNotFound,
        ),
        (
            fx.line(fx.cream, Some(order.lines[0].id), "1"),
            IssueLineRejection::SalesLineItemMismatch,
        ),
    ] {
        assert_eq!(
            fx.sale(None, so, vec![line]).await,
            IssueWrite::LinesRejected(vec![(1, expected)])
        );
    }
    let loose = fx.line(fx.serum, Some(order.lines[0].id), "1");
    assert_eq!(
        fx.sale(Some(fx.customer), None, vec![loose]).await,
        IssueWrite::LinesRejected(vec![(1, IssueLineRejection::SalesLineNotAllowed)])
    );
    assert_eq!(
        fx.sale(Some(fx.other_customer), so, vec![]).await,
        IssueWrite::SalesOrderCustomerMismatch
    );
    let draft = fx.draft_order(&[(fx.serum, "1")]).await;
    assert_eq!(
        fx.sale(None, Some(draft.order.id), vec![]).await,
        IssueWrite::SalesOrderNotOpen(SoStatus::Draft)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn close_cancel_and_reopen_respect_draft_and_posted_issues(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed(&[(fx.serum, "10")]).await;
    let id = order.order.id;
    let cancel = || {
        fx.orders
            .cancel(id, fx.user, "khách đổi ý".into(), &fx.actor)
    };
    let close = || fx.orders.close(id, fx.user, "giao thiếu".into(), &fx.actor);

    let first = fx.delivery(&order, "4").await;
    assert_eq!(
        cancel().await.unwrap(),
        SoWrite::DraftIssues(vec![first.issue.issue_number.clone()])
    );
    issue_done(fx.post(first.issue.id).await);
    assert_eq!(cancel().await.unwrap(), SoWrite::HasDeliveries);

    let second = fx.delivery(&order, "1").await;
    assert_eq!(
        close().await.unwrap(),
        SoWrite::DraftIssues(vec![second.issue.issue_number.clone()])
    );
    issue_done(fx.issues.delete(second.issue.id, &fx.actor).await.unwrap());
    assert_eq!(
        so_done(close().await.unwrap()).order.status,
        SoStatus::Closed
    );

    assert_eq!(
        fx.cancel(first.issue.id).await,
        IssueWrite::SalesOrderClosed(order.order.so_number.clone())
    );
    let reopened = so_done(fx.orders.reopen(id, fx.user, &fx.actor).await.unwrap());
    assert_eq!(reopened.order.status, SoStatus::PartiallyDelivered);
    issue_done(fx.cancel(first.issue.id).await);
    let cancelled = so_done(cancel().await.unwrap());
    assert_eq!(cancelled.order.status, SoStatus::Cancelled);
    assert_eq!(
        trail(&cancelled.events),
        [
            (DocumentAction::Confirm, None, fx.user),
            (DocumentAction::Close, Some("giao thiếu".into()), fx.user),
            (DocumentAction::Reopen, None, fx.user),
            (DocumentAction::Cancel, Some("khách đổi ý".into()), fx.user),
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn old_drafts_need_a_customer_before_posting(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let draft = issue_done(
        fx.sale(None, None, vec![fx.line(fx.serum, None, "3")])
            .await,
    );
    let id = draft.issue.id;
    assert_eq!(draft.issue.customer, None);
    assert_eq!(fx.post(id).await, IssueWrite::CustomerRequired);

    let patch = StockIssuePatch {
        customer_id: Some(fx.other_customer),
        ship_address: Some(Some("5 Hai Bà Trưng".into())),
        ..Default::default()
    };
    let updated = issue_done(
        fx.issues
            .update(id, patch.clone(), &fx.actor)
            .await
            .unwrap(),
    );
    assert_eq!(updated.issue.customer.unwrap().id, fx.other_customer);
    assert_eq!(
        updated.issue.ship_address.as_deref(),
        Some("5 Hai Bà Trưng")
    );
    let posted = issue_done(fx.post(id).await);
    assert_eq!(posted.issue.status, StockDocStatus::Posted);

    let order = fx.confirmed(&[(fx.serum, "10")]).await;
    let linked = fx.delivery(&order, "1").await;
    assert_eq!(
        fx.issues
            .update(linked.issue.id, patch, &fx.actor)
            .await
            .unwrap(),
        IssueWrite::SalesOrderCustomerMismatch
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn availability_warns_without_counting_stock_twice(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed(&[(fx.serum, "80"), (fx.serum, "50")]).await;
    let lines = fx
        .orders
        .availability(order.order.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lines[0].short_qty_base, Decimal::ZERO);
    assert_eq!(lines[1].short_qty_base, dec("30"));
}
