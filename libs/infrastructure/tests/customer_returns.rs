use chrono::{DateTime, Duration, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        customer_return::{CustomerReturnDetail, ReturnDecision},
        inventory_period::PeriodMonth,
        sales_order::{SalesOrderDetail, SoStatus},
        stock::{LotStatus, MovementRecord, MovementType, StockDocKind, StockDocStatus},
        stock_issue::{IssueType, StockIssueDetail},
    },
    pagination::PageRequest,
    repositories::{
        RepoError,
        customer_return::{
            CustomerReturnFilter, CustomerReturnLinePatch, CustomerReturnPatch, CustomerReturnRepo,
            LineDecision, NewCustomerReturn, NewCustomerReturnLine, ReturnLineRejection,
            ReturnWrite, Returnable,
        },
        inventory_period::{
            CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED, CloseWrite, InventoryPeriodRepo,
        },
        sales::{NewSalesOrder, NewSoLine, SalesOrderRepo, SoWrite},
        stock::{MovementFilter, StockQueryRepo},
        stock_count::{CountScope, CountWrite, NewStockCount, StockCountRepo},
        stock_issue::{IssueWrite, NewIssueLine, NewStockIssue, StockIssueRepo},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
        stock_transfer::{NewStockTransfer, NewTransferLine, StockTransferRepo, TransferWrite},
    },
};
use infrastructure::{
    repositories::{
        sales::{customer_return::PgCustomerReturnRepo, sales_order::PgSalesOrderRepo},
        stock::{
            count::PgStockCountRepo, issue::PgStockIssueRepo, opening::PgStockOpeningRepo,
            period::PgInventoryPeriodRepo, query::PgStockQueryRepo, transfer::PgStockTransferRepo,
        },
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 100,
};

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn done<T: std::fmt::Debug>(w: ReturnWrite<T>) -> T {
    match w {
        ReturnWrite::Done(v) => v,
        other => panic!("phiếu khách trả: {other:?}"),
    }
}

fn issue_done<T: std::fmt::Debug>(w: IssueWrite<T>) -> T {
    match w {
        IssueWrite::Done(v) => v,
        other => panic!("phiếu xuất: {other:?}"),
    }
}

async fn add_bin(pool: &PgPool, zone: Uuid, code: &str, bin_type: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
         VALUES ($1, $2, $2, $3) RETURNING id",
    )
    .bind(zone)
    .bind(code)
    .bind(bin_type)
    .fetch_one(pool)
    .await
    .unwrap()
}

struct Fx {
    pool: PgPool,
    orders: PgSalesOrderRepo,
    issues: PgStockIssueRepo,
    returns: PgCustomerReturnRepo,
    transfers: PgStockTransferRepo,
    user: Uuid,
    actor: String,
    kg: Uuid,
    item: Uuid,
    lot: Uuid,
    customer: Uuid,
    location: Uuid,
    shelf: Uuid,
    back: Uuid,
    scrap: Uuid,
    foreign_back: Uuid,
    last_month: PeriodMonth,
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
        let item: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc) \
             VALUES ('SERUM', 'Serum', 'RAW_MATERIAL', $1, FALSE, FALSE) RETURNING id",
        )
        .bind(kg)
        .fetch_one(&pool)
        .await
        .unwrap();
        let customer: Uuid = sqlx::query_scalar(
            "INSERT INTO customers (code, name) VALUES ('KH01', 'Khách 01') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let location: Uuid = sqlx::query_scalar(
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut zones = Vec::new();
        for (code, zone_type) in [("NL", "RAW_MATERIAL"), ("TP", "FINISHED_GOOD")] {
            zones.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                     VALUES ($1, $2, $2, $3) RETURNING id",
                )
                .bind(location)
                .bind(code)
                .bind(zone_type)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let shelf = add_bin(&pool, zones[0], "A01", "PRESERVATION").await;
        let back = add_bin(&pool, zones[0], "R01", "RETURNS").await;
        let scrap = add_bin(&pool, zones[0], "H01", "DISPOSAL").await;
        let foreign_back = add_bin(&pool, zones[1], "R02", "RETURNS").await;
        let today: NaiveDate =
            sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
                .fetch_one(&pool)
                .await
                .unwrap();
        let last_month = PeriodMonth::of(today).prev();
        let mut fx = Self {
            orders: PgSalesOrderRepo::new(pool.clone()),
            issues: PgStockIssueRepo::new(pool.clone()),
            returns: PgCustomerReturnRepo::new(pool.clone()),
            transfers: PgStockTransferRepo::new(pool.clone()),
            pool,
            actor: user.to_string(),
            user,
            kg,
            item,
            lot: Uuid::nil(),
            customer,
            location,
            shelf,
            back,
            scrap,
            foreign_back,
            last_month,
        };
        fx.lot = fx.opening().await;
        fx
    }

    async fn opening(&self) -> Uuid {
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let opening = NewStockOpening {
            opening_date: self.last_month.first_day(),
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
        let OpeningWrite::Done(posted) = repo
            .post(draft.opening.id, self.user, &self.actor)
            .await
            .unwrap()
        else {
            panic!("ghi sổ tồn đầu kỳ");
        };
        posted.lines[0].lot.as_ref().unwrap().id
    }

    async fn confirmed(&self, qty: &str) -> SalesOrderDetail {
        let order = NewSalesOrder {
            customer_id: self.customer,
            customer_po_no: None,
            order_date: None,
            expected_delivery_date: None,
            ship_address: None,
            ship_contact: None,
            ship_phone: None,
            currency: Currency::Vnd,
            exchange_rate: Decimal::ONE,
            shipping_fee: Decimal::ZERO,
            discount_amount: Decimal::ZERO,
            notes: None,
            created_by: self.user,
            lines: vec![NewSoLine {
                item_id: self.item,
                uom_id: self.kg,
                ordered_qty: dec(qty),
                unit_price: dec("50000"),
                vat_rate_pct: dec("10"),
                notes: None,
            }],
        };
        let SoWrite::Done(d) = self.orders.create(order, &self.actor).await.unwrap() else {
            panic!("tạo đơn bán");
        };
        let confirmed = self
            .orders
            .confirm(d.order.id, d.order.revision, self.user, &self.actor)
            .await
            .unwrap();
        let SoWrite::Done(d) = confirmed else {
            panic!("xác nhận đơn bán");
        };
        d
    }

    async fn draft_issue(
        &self,
        order: Option<&SalesOrderDetail>,
        issued_at: Option<DateTime<Utc>>,
        qty: &str,
    ) -> IssueWrite<StockIssueDetail> {
        let issue = NewStockIssue {
            issue_type: IssueType::Sale,
            production_order_id: None,
            vendor_id: None,
            customer_id: Some(self.customer),
            sales_order_id: order.map(|o| o.order.id),
            ship_address: None,
            counterparty: None,
            issued_at,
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
                sales_order_line_id: order.map(|o| o.lines[0].id),
                notes: None,
                substitute: None,
            }],
        };
        self.issues.create(issue, &self.actor).await.unwrap()
    }

    async fn sold_at(
        &self,
        order: Option<&SalesOrderDetail>,
        issued_at: Option<DateTime<Utc>>,
        qty: &str,
    ) -> StockIssueDetail {
        let draft = issue_done(self.draft_issue(order, issued_at, qty).await);
        issue_done(
            self.issues
                .post(draft.issue.id, self.user, &self.actor)
                .await
                .unwrap(),
        )
    }

    async fn sold(&self, qty: &str) -> StockIssueDetail {
        self.sold_at(None, None, qty).await
    }

    fn ret_line(&self, issue: &StockIssueDetail, qty: &str) -> NewCustomerReturnLine {
        NewCustomerReturnLine {
            issue_line_id: issue.lines[0].id,
            storage_bin_id: self.back,
            uom_id: None,
            qty: dec(qty),
            notes: None,
        }
    }

    async fn try_draft(
        &self,
        issue_id: Uuid,
        returned_at: Option<DateTime<Utc>>,
        lines: Vec<NewCustomerReturnLine>,
    ) -> ReturnWrite<CustomerReturnDetail> {
        let ret = NewCustomerReturn {
            issue_id,
            returned_at,
            reason: "Vỏ hộp móp".into(),
            notes: None,
            created_by: self.user,
            lines,
        };
        self.returns.create(ret, &self.actor).await.unwrap()
    }

    async fn draft(&self, issue: &StockIssueDetail, qty: &str) -> CustomerReturnDetail {
        let lines = vec![self.ret_line(issue, qty)];
        done(self.try_draft(issue.issue.id, None, lines).await)
    }

    async fn post(&self, d: &CustomerReturnDetail) -> ReturnWrite<CustomerReturnDetail> {
        self.returns
            .post(d.header.id, d.header.revision, self.user, &self.actor)
            .await
            .unwrap()
    }

    async fn returned(&self, issue: &StockIssueDetail, qty: &str) -> CustomerReturnDetail {
        let draft = self.draft(issue, qty).await;
        done(self.post(&draft).await)
    }

    async fn cancel(&self, d: &CustomerReturnDetail) -> ReturnWrite<CustomerReturnDetail> {
        self.returns
            .cancel(d.header.id, self.user, "nhập nhầm".into(), &self.actor)
            .await
            .unwrap()
    }

    async fn decide(
        &self,
        d: &CustomerReturnDetail,
        decision: LineDecision,
    ) -> ReturnWrite<CustomerReturnDetail> {
        self.returns
            .decide(d.header.id, d.lines[0].id, decision, self.user, &self.actor)
            .await
            .unwrap()
    }

    async fn balance(&self, bin: Uuid) -> (Decimal, Decimal) {
        sqlx::query_as(
            "SELECT COALESCE(sum(qty_base), 0), COALESCE(sum(reserved_qty_base), 0) \
             FROM stock_balances WHERE lot_id = $1 AND storage_bin_id = $2",
        )
        .bind(self.lot)
        .bind(bin)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn book_value(&self) -> Decimal {
        sqlx::query_scalar(
            "SELECT COALESCE(sum(value_vnd), 0) FROM inventory_movements WHERE lot_id = $1",
        )
        .bind(self.lot)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn transfer(&self, from: Uuid, to: Uuid, qty: &str) -> bool {
        let transfer = NewStockTransfer {
            transferred_at: None,
            reason: None,
            notes: None,
            created_by: self.user,
            lines: vec![NewTransferLine {
                lot_id: self.lot,
                from_bin_id: from,
                to_bin_id: to,
                uom_id: Some(self.kg),
                qty: dec(qty),
                notes: None,
            }],
        };
        let draft = match self.transfers.create(transfer, &self.actor).await.unwrap() {
            TransferWrite::Done(d) => d,
            other => panic!("tạo phiếu chuyển: {other:?}"),
        };
        match self
            .transfers
            .post(draft.transfer.id, self.user, &self.actor)
            .await
            .unwrap()
        {
            TransferWrite::Done(_) => true,
            TransferWrite::Shortfall(_) => false,
            other => panic!("ghi sổ phiếu chuyển: {other:?}"),
        }
    }

    async fn movements(&self, kind: StockDocKind) -> Vec<MovementRecord> {
        PgStockQueryRepo::new(self.pool.clone())
            .movements(&MovementFilter::default(), PAGE)
            .await
            .unwrap()
            .items
            .into_iter()
            .filter(|m| m.document.kind == kind)
            .collect()
    }

    async fn order(&self, id: Uuid) -> SalesOrderDetail {
        self.orders.find(id).await.unwrap().unwrap()
    }
}

fn exceeds(returnable: &str) -> ReturnLineRejection {
    ReturnLineRejection::ExceedsIssued {
        returnable: dec(returnable),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn customers_never_return_more_than_they_received(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let issue = fx.sold("10").await;
    let id = issue.issue.id;

    let split = vec![fx.ret_line(&issue, "6"), fx.ret_line(&issue, "5")];
    assert_eq!(
        fx.try_draft(id, None, split).await,
        ReturnWrite::LinesRejected(vec![(2, exceeds("4"))])
    );

    let first = fx.draft(&issue, "4").await;
    assert!(first.header.return_number.starts_with("CR"));
    let add = |qty| {
        fx.returns
            .add_line(first.header.id, fx.ret_line(&issue, qty), &fx.actor)
    };
    assert_eq!(
        add("7").await.unwrap(),
        ReturnWrite::LinesRejected(vec![(2, exceeds("6"))])
    );
    let line_id = first.lines[0].id;
    let set_qty = |qty| {
        let patch = CustomerReturnLinePatch {
            qty: Some(dec(qty)),
            ..Default::default()
        };
        fx.returns
            .update_line(first.header.id, line_id, patch, &fx.actor)
    };
    assert_eq!(
        set_qty("10.5").await.unwrap(),
        ReturnWrite::LinesRejected(vec![(1, exceeds("10"))])
    );
    let first = done(set_qty("7").await.unwrap());
    let second = fx.draft(&issue, "7").await;
    let (a, b) = tokio::join!(fx.post(&first), fx.post(&second));
    let refused = ReturnWrite::LinesRejected(vec![(1, exceeds("3"))]);
    let posted = [&a, &b]
        .iter()
        .filter(|r| matches!(r, ReturnWrite::Done(_)))
        .count();
    assert_eq!(posted, 1, "{a:?} / {b:?}");
    assert!(a == refused || b == refused, "{a:?} / {b:?}");

    let Returnable::Lines(lines) = fx.returns.returnable(id).await.unwrap() else {
        panic!("phiếu xuất trả được");
    };
    assert_eq!(lines[0].returned_qty_base, dec("7"));
    assert_eq!(lines[0].returnable_qty_base(), dec("3"));
    fx.returned(&issue, "3").await;
    assert_eq!(
        fx.try_draft(id, None, vec![fx.ret_line(&issue, "0.001")])
            .await,
        ReturnWrite::LinesRejected(vec![(1, exceeds("0"))])
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn returned_stock_is_held_until_qc_accepts_it(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let issue = fx.sold("40").await;
    let ret = fx.returned(&issue, "10").await;
    assert_eq!(ret.header.status, StockDocStatus::Posted);
    assert_eq!(ret.header.qc_pending_count, 1);
    assert_eq!(ret.lines[0].decision, Some(ReturnDecision::Pending));
    assert_eq!(ret.lines[0].lot.id, fx.lot);
    assert_eq!(fx.balance(fx.back).await, (dec("10"), dec("10")));

    let pending = CustomerReturnFilter {
        q: Some("KH01".into()),
        status: None,
        customer_id: Some(fx.customer),
        sales_order_id: None,
        issue_id: None,
        lot_id: Some(fx.lot),
        qc_pending: Some(true),
        date_from: None,
        date_to: None,
        sort: vec![],
    };
    assert_eq!(fx.returns.list(&pending, PAGE).await.unwrap().total, 1);

    assert!(!fx.transfer(fx.back, fx.shelf, "1").await);
    issue_done(fx.draft_issue(None, None, "60").await);
    fx.sold("60").await;
    assert_eq!(fx.balance(fx.shelf).await.0, Decimal::ZERO);
    assert!(matches!(
        fx.draft_issue(None, None, "1").await,
        IssueWrite::LinesRejected(_)
    ));

    sqlx::query("UPDATE lots SET status = 'QUARANTINE' WHERE id = $1")
        .bind(fx.lot)
        .execute(&fx.pool)
        .await
        .unwrap();
    let accept = || LineDecision::Accept {
        notes: Some("Nguyên seal".into()),
    };
    assert_eq!(
        fx.decide(&ret, accept()).await,
        ReturnWrite::LotNotReleased(LotStatus::Quarantine)
    );
    sqlx::query("UPDATE lots SET status = 'RELEASED' WHERE id = $1")
        .bind(fx.lot)
        .execute(&fx.pool)
        .await
        .unwrap();

    let accepted = done(fx.decide(&ret, accept()).await);
    let line = &accepted.lines[0];
    assert_eq!(line.decision, Some(ReturnDecision::Accepted));
    assert_eq!(line.decided_by.as_ref().unwrap().id, fx.user);
    assert_eq!(line.decision_notes.as_deref(), Some("Nguyên seal"));
    assert_eq!(accepted.header.qc_pending_count, 0);
    assert_eq!(fx.returns.list(&pending, PAGE).await.unwrap().total, 0);
    assert_eq!(fx.balance(fx.back).await, (dec("10"), Decimal::ZERO));
    assert_eq!(fx.decide(&ret, accept()).await, ReturnWrite::AlreadyDecided);
    assert_eq!(fx.cancel(&ret).await, ReturnWrite::HasDecisions);

    assert!(fx.transfer(fx.back, fx.shelf, "10").await);
    fx.sold("10").await;
    assert_eq!(fx.book_value().await, Decimal::ZERO);
}

#[sqlx::test(migrations = "./migrations")]
async fn rejected_returns_are_scrapped_from_the_returns_bin(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let issue = fx.sold("40").await;
    let ret = fx.returned(&issue, "10").await;
    let reject = || LineDecision::Reject {
        notes: "Đã mở nắp".into(),
    };
    let rejected = done(fx.decide(&ret, reject()).await);
    assert_eq!(rejected.lines[0].decision, Some(ReturnDecision::Rejected));
    assert_eq!(
        rejected.lines[0].decision_notes.as_deref(),
        Some("Đã mở nắp")
    );
    assert_eq!(fx.balance(fx.back).await, (Decimal::ZERO, Decimal::ZERO));
    assert_eq!(fx.book_value().await, dec("600000"));
    let hold: String = sqlx::query_scalar(
        "SELECT status FROM stock_reservations WHERE customer_return_line_id = $1",
    )
    .bind(ret.lines[0].id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(hold, "CONSUMED");

    let mut moves: Vec<(MovementType, Decimal, Decimal, String)> = fx
        .movements(StockDocKind::CustomerReturn)
        .await
        .into_iter()
        .map(|m| (m.movement_type, m.qty_base, m.value_vnd, m.document.number))
        .collect();
    moves.sort_by_key(|m| m.1);
    let number = ret.header.return_number.clone();
    assert_eq!(
        moves,
        [
            (
                MovementType::Scrap,
                dec("-10"),
                dec("-100000"),
                number.clone()
            ),
            (
                MovementType::CustomerReturn,
                dec("10"),
                dec("100000"),
                number
            ),
        ]
    );
    assert_eq!(fx.decide(&ret, reject()).await, ReturnWrite::AlreadyDecided);
    assert_eq!(fx.cancel(&ret).await, ReturnWrite::HasDecisions);
}

#[sqlx::test(migrations = "./migrations")]
async fn returns_count_on_the_order_without_changing_its_status(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed("10").await;
    let so = order.order.id;
    let issue = fx.sold_at(Some(&order), None, "10").await;
    let ret = fx.returned(&issue, "4").await;
    assert_eq!(ret.header.sales_order.as_ref().unwrap().id, so);
    assert_eq!(ret.header.customer.id, fx.customer);
    let now = fx.order(so).await;
    assert_eq!(now.order.status, SoStatus::Delivered);
    assert_eq!(now.lines[0].returned_qty_base, dec("4"));
    assert_eq!(now.lines[0].delivered_qty_base, dec("10"));

    let blocked = fx
        .issues
        .cancel(issue.issue.id, fx.user, "nhầm".into(), &fx.actor)
        .await
        .unwrap();
    assert_eq!(
        blocked,
        IssueWrite::HasCustomerReturns(vec![ret.header.return_number.clone()])
    );

    let cancelled = done(fx.cancel(&ret).await);
    assert_eq!(cancelled.header.status, StockDocStatus::Cancelled);
    assert_eq!(cancelled.header.qc_pending_count, 0);
    assert_eq!(cancelled.lines[0].decision, None);
    assert_eq!(fx.balance(fx.back).await, (Decimal::ZERO, Decimal::ZERO));
    let now = fx.order(so).await;
    assert_eq!(now.order.status, SoStatus::Delivered);
    assert_eq!(now.lines[0].returned_qty_base, Decimal::ZERO);
    assert_eq!(
        fx.cancel(&ret).await,
        ReturnWrite::WrongStatus(StockDocStatus::Cancelled)
    );
    issue_done(
        fx.issues
            .cancel(issue.issue.id, fx.user, "nhầm".into(), &fx.actor)
            .await
            .unwrap(),
    );
    assert_eq!(fx.book_value().await, dec("1000000"));
    assert_eq!(
        fx.returns.returnable(issue.issue.id).await.unwrap(),
        Returnable::IssueNotReturnable
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn drafts_check_bins_dates_and_revisions(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let pending = issue_done(fx.draft_issue(None, None, "5").await);
    assert_eq!(
        fx.try_draft(pending.issue.id, None, vec![]).await,
        ReturnWrite::IssueNotReturnable
    );
    assert_eq!(
        fx.try_draft(Uuid::now_v7(), None, vec![]).await,
        ReturnWrite::IssueNotFound
    );

    let issue = fx.sold("10").await;
    let id = issue.issue.id;
    let in_bin = |bin| NewCustomerReturnLine {
        storage_bin_id: bin,
        ..fx.ret_line(&issue, "1")
    };
    let unknown = NewCustomerReturnLine {
        issue_line_id: pending.lines[0].id,
        ..fx.ret_line(&issue, "1")
    };
    let lines = vec![
        in_bin(fx.shelf),
        in_bin(fx.scrap),
        in_bin(fx.foreign_back),
        in_bin(Uuid::now_v7()),
        unknown,
    ];
    assert_eq!(
        fx.try_draft(id, None, lines).await,
        ReturnWrite::LinesRejected(vec![
            (1, ReturnLineRejection::BinTypeNotAllowed),
            (2, ReturnLineRejection::BinTypeNotAllowed),
            (3, ReturnLineRejection::BinZoneMismatch),
            (4, ReturnLineRejection::BinNotFound),
            (5, ReturnLineRejection::IssueLineNotFound),
        ])
    );

    let before = issue.issue.issued_at - Duration::seconds(1);
    assert_eq!(
        fx.try_draft(id, Some(before), vec![]).await,
        ReturnWrite::BeforeIssued
    );

    let empty = done(fx.try_draft(id, None, vec![]).await);
    assert_eq!(fx.post(&empty).await, ReturnWrite::NoLines);
    let patch = |returned_at, reason: Option<&str>| CustomerReturnPatch {
        returned_at,
        reason: reason.map(str::to_owned),
        notes: None,
    };
    let update = |revision, p| fx.returns.update(empty.header.id, revision, p, &fx.actor);
    let revision = empty.header.revision;
    assert_eq!(
        update(revision, patch(Some(before), None)).await.unwrap(),
        ReturnWrite::BeforeIssued
    );
    let renamed = done(
        update(revision, patch(None, Some("Giao nhầm màu")))
            .await
            .unwrap(),
    );
    assert_eq!(renamed.header.reason, "Giao nhầm màu");
    assert!(renamed.header.revision > revision);
    assert_eq!(
        update(revision, patch(None, Some("x"))).await.unwrap(),
        ReturnWrite::Stale
    );
    let filled = done(
        fx.returns
            .add_line(empty.header.id, fx.ret_line(&issue, "1"), &fx.actor)
            .await
            .unwrap(),
    );
    assert!(filled.header.revision > renamed.header.revision);
    assert_eq!(fx.post(&renamed).await, ReturnWrite::Stale);
    let posted = done(fx.post(&filled).await);
    assert_eq!(
        fx.returns
            .delete(posted.header.id, &fx.actor)
            .await
            .unwrap(),
        ReturnWrite::WrongStatus(StockDocStatus::Posted)
    );

    let pair = fx.draft(&issue, "1").await;
    let pair = done(
        fx.returns
            .add_line(pair.header.id, fx.ret_line(&issue, "2"), &fx.actor)
            .await
            .unwrap(),
    );
    let ids: Vec<Uuid> = pair.lines.iter().map(|l| l.id).collect();
    let flipped: Vec<Uuid> = ids.iter().rev().copied().collect();
    let ReturnWrite::Done(moved) = fx
        .returns
        .reorder_lines(pair.header.id, flipped.clone(), &fx.actor)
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
        fx.returns
            .reorder_lines(pair.header.id, vec![ids[0]], &fx.actor)
            .await
            .unwrap(),
        ReturnWrite::LinesChanged
    ));

    let spare = fx.draft(&issue, "1").await;
    done(fx.returns.delete(spare.header.id, &fx.actor).await.unwrap());
    assert_eq!(fx.returns.find(spare.header.id).await.unwrap(), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn closed_periods_and_counts_stop_returns(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let sold_at = fx
        .last_month
        .first_day()
        .and_hms_opt(5, 0, 0)
        .unwrap()
        .and_utc()
        + Duration::days(2);
    let issue = fx.sold_at(None, Some(sold_at), "10").await;
    let late = done(
        fx.try_draft(
            issue.issue.id,
            Some(sold_at + Duration::days(1)),
            vec![fx.ret_line(&issue, "2")],
        )
        .await,
    );
    let periods = PgInventoryPeriodRepo::new(fx.pool.clone());
    let CloseWrite::Done(closed) = periods
        .close(fx.last_month, fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("khoá kỳ");
    };
    assert_eq!(closed.draft_count, 1);
    let refused = fx
        .returns
        .post(late.header.id, late.header.revision, fx.user, &fx.actor)
        .await;
    assert!(
        matches!(&refused, Err(RepoError::CheckViolation(c))
            if c == CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED),
        "{refused:?}"
    );
    assert_eq!(fx.balance(fx.back).await.0, Decimal::ZERO);

    let held = fx.returned(&issue, "2").await;
    let draft = fx.draft(&issue, "1").await;
    let counts = PgStockCountRepo::new(fx.pool.clone());
    let scope = CountScope {
        location_id: fx.location,
        zone_id: None,
        storage_bin_id: Some(fx.back),
    };
    let zone: Uuid = sqlx::query_scalar("SELECT zone_id FROM storage_bins WHERE id = $1")
        .bind(fx.back)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    let CountWrite::Done(count) = counts
        .create(
            NewStockCount {
                scope: CountScope {
                    zone_id: Some(zone),
                    ..scope
                },
                notes: None,
                created_by: fx.user,
            },
            &fx.actor,
        )
        .await
        .unwrap()
    else {
        panic!("tạo kiểm kê");
    };
    let CountWrite::Done(_) = counts
        .start(count.count.id, fx.user, &fx.actor)
        .await
        .unwrap()
    else {
        panic!("bắt đầu kiểm kê");
    };
    assert_eq!(
        fx.post(&draft).await,
        ReturnWrite::LinesRejected(vec![(1, ReturnLineRejection::BinCounting)])
    );
    assert!(matches!(
        fx.cancel(&held).await,
        ReturnWrite::BinsCounting(_)
    ));
    let reject = LineDecision::Reject {
        notes: "Vỡ".into()
    };
    assert!(matches!(
        fx.decide(&held, reject).await,
        ReturnWrite::BinsCounting(_)
    ));
    assert_eq!(fx.balance(fx.back).await, (dec("2"), dec("2")));
    done(fx.decide(&held, LineDecision::Accept { notes: None }).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn cancelling_after_a_cost_change_keeps_value_at_lot_cost(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let issue = fx.sold("40").await;
    let ret = fx.returned(&issue, "10").await;
    assert_eq!(fx.book_value().await, dec("700000"));
    sqlx::query("UPDATE lots SET unit_cost_vnd = unit_cost_vnd + 100 WHERE id = $1")
        .bind(fx.lot)
        .execute(&fx.pool)
        .await
        .unwrap();
    done(fx.cancel(&ret).await);
    let values: Vec<Decimal> = fx
        .movements(StockDocKind::CustomerReturn)
        .await
        .iter()
        .map(|m| m.value_vnd)
        .collect();
    assert_eq!(values.iter().copied().sum::<Decimal>(), dec("-1000"));
    assert_eq!(fx.book_value().await, dec("599000"));
}
