use chrono::{Days, NaiveDate};
use domain::{
    entities::{
        currency::Currency,
        customer_invoice::{
            CustomerInvoiceDetail, CustomerInvoiceKind, CustomerInvoiceLineType,
            CustomerInvoiceStatus, SettlementSourceKind,
        },
        customer_return::CustomerReturnDetail,
        inventory_period::PeriodMonth,
        payable::InvoicePaymentStatus,
        sales_order::SalesOrderDetail,
        stock::LotStatus,
        stock_issue::{IssueType, StockIssueDetail},
    },
    pagination::PageRequest,
    repositories::{
        RepoError,
        customer_invoice::{
            CustomerInvoiceFilter, CustomerInvoiceLinePatch, CustomerInvoiceLineRejection,
            CustomerInvoiceLineTarget, CustomerInvoicePatch, CustomerInvoiceRepo,
            CustomerInvoiceWrite, InvoiceableFilter, NewCustomerInvoice, NewCustomerInvoiceLine,
            NewSettlement, SettlementRejection, UIDX_CUSTOMER_INVOICES_SERIES_NUMBER,
        },
        customer_return::{
            CustomerReturnRepo, NewCustomerReturn, NewCustomerReturnLine, ReturnWrite,
        },
        sales::{NewSalesOrder, NewSoLine, SalesOrderRepo, SoWrite},
        stock_issue::{IssueWrite, NewIssueLine, NewStockIssue, StockIssueRepo},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
    },
};
use infrastructure::{
    repositories::{
        sales::{
            customer_invoice::PgCustomerInvoiceRepo, customer_return::PgCustomerReturnRepo,
            sales_order::PgSalesOrderRepo,
        },
        stock::{issue::PgStockIssueRepo, opening::PgStockOpeningRepo},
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

type Write<T> = CustomerInvoiceWrite<T>;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn done<T: std::fmt::Debug>(w: Write<T>) -> T {
    match w {
        Write::Done(v) => v,
        other => panic!("hoá đơn bán: {other:?}"),
    }
}

fn issue_done<T: std::fmt::Debug>(w: IssueWrite<T>) -> T {
    match w {
        IssueWrite::Done(v) => v,
        other => panic!("phiếu xuất: {other:?}"),
    }
}

fn return_done<T: std::fmt::Debug>(w: ReturnWrite<T>) -> T {
    match w {
        ReturnWrite::Done(v) => v,
        other => panic!("phiếu trả: {other:?}"),
    }
}

struct Fx {
    pool: PgPool,
    orders: PgSalesOrderRepo,
    issues: PgStockIssueRepo,
    returns: PgCustomerReturnRepo,
    invoices: PgCustomerInvoiceRepo,
    user: Uuid,
    approver: Uuid,
    actor: String,
    kg: Uuid,
    item: Uuid,
    customer: Uuid,
    other_customer: Uuid,
    shelf: Uuid,
    back: Uuid,
    today: NaiveDate,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let mut users = Vec::new();
        for name in ["ketoan", "duyet"] {
            users.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO users (email, username, status, password_hash) \
                     VALUES ($1 || '@test.vn', $1, 'ACTIVE', 'x') RETURNING id",
                )
                .bind(name)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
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
        let mut customers = Vec::new();
        for (code, term) in [("KH01", Some(30)), ("KH02", None)] {
            customers.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO customers (code, name, payment_term_days) \
                     VALUES ($1, 'Khách ' || $1, $2) RETURNING id",
                )
                .bind(code)
                .bind(term)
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
        let mut bins = Vec::new();
        for (code, bin_type) in [("A01", "PRESERVATION"), ("R01", "RETURNS")] {
            bins.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                     VALUES ($1, $2, $2, $3) RETURNING id",
                )
                .bind(zone)
                .bind(code)
                .bind(bin_type)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let today: NaiveDate =
            sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
                .fetch_one(&pool)
                .await
                .unwrap();
        let fx = Self {
            orders: PgSalesOrderRepo::new(pool.clone()),
            issues: PgStockIssueRepo::new(pool.clone()),
            returns: PgCustomerReturnRepo::new(pool.clone()),
            invoices: PgCustomerInvoiceRepo::new(pool.clone()),
            pool,
            actor: users[0].to_string(),
            user: users[0],
            approver: users[1],
            kg,
            item,
            customer: customers[0],
            other_customer: customers[1],
            shelf: bins[0],
            back: bins[1],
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

    async fn sold(&self, order: &SalesOrderDetail, qty: &str) -> StockIssueDetail {
        let issue = NewStockIssue {
            issue_type: IssueType::Sale,
            production_order_id: None,
            vendor_id: None,
            customer_id: Some(self.customer),
            sales_order_id: Some(order.order.id),
            ship_address: None,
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
        let draft = issue_done(self.issues.create(issue, &self.actor).await.unwrap());
        issue_done(
            self.issues
                .post(draft.issue.id, self.user, &self.actor)
                .await
                .unwrap(),
        )
    }

    async fn returned(&self, issue: &StockIssueDetail, qty: &str) -> CustomerReturnDetail {
        let ret = NewCustomerReturn {
            issue_id: issue.issue.id,
            returned_at: None,
            reason: "Vỏ hộp móp".into(),
            notes: None,
            created_by: self.user,
            lines: vec![NewCustomerReturnLine {
                issue_line_id: issue.lines[0].id,
                storage_bin_id: self.back,
                uom_id: None,
                qty: dec(qty),
                notes: None,
            }],
        };
        let draft = return_done(self.returns.create(ret, &self.actor).await.unwrap());
        return_done(
            self.returns
                .post(
                    draft.header.id,
                    draft.header.revision,
                    self.user,
                    &self.actor,
                )
                .await
                .unwrap(),
        )
    }

    fn new_invoice(&self, kind: CustomerInvoiceKind) -> NewCustomerInvoice {
        NewCustomerInvoice {
            kind,
            customer_id: self.customer,
            original_invoice_id: None,
            series: None,
            number: None,
            invoice_date: self.today,
            due_date: None,
            currency: None,
            exchange_rate: None,
            amount: None,
            notes: None,
            created_by: self.user,
            issue_ids: vec![],
            return_ids: vec![],
            lines: vec![],
        }
    }

    fn goods(&self, issue: &StockIssueDetail, qty: &str) -> NewCustomerInvoiceLine {
        NewCustomerInvoiceLine {
            target: CustomerInvoiceLineTarget::IssueLine(issue.lines[0].id),
            qty: dec(qty),
            unit_price: None,
            vat_rate_pct: None,
            notes: None,
        }
    }

    fn credit(&self, ret: &CustomerReturnDetail, qty: &str) -> NewCustomerInvoiceLine {
        NewCustomerInvoiceLine {
            target: CustomerInvoiceLineTarget::ReturnLine(ret.lines[0].id),
            qty: dec(qty),
            unit_price: None,
            vat_rate_pct: None,
            notes: None,
        }
    }

    async fn create(&self, invoice: NewCustomerInvoice) -> Write<CustomerInvoiceDetail> {
        self.invoices.create(invoice, &self.actor).await.unwrap()
    }

    async fn draft_invoice(
        &self,
        number: &str,
        lines: Vec<NewCustomerInvoiceLine>,
    ) -> CustomerInvoiceDetail {
        let mut invoice = self.new_invoice(CustomerInvoiceKind::Invoice);
        invoice.series = Some("1C26TAA".into());
        invoice.number = Some(number.into());
        invoice.lines = lines;
        done(self.create(invoice).await)
    }

    async fn post(&self, d: &CustomerInvoiceDetail) -> Write<CustomerInvoiceDetail> {
        self.invoices
            .post(d.invoice.id, d.invoice.revision, self.user, &self.actor)
            .await
            .unwrap()
    }

    async fn cancel(&self, id: Uuid) -> Write<CustomerInvoiceDetail> {
        self.invoices
            .cancel(id, self.user, "Lập sai".into(), &self.actor)
            .await
            .unwrap()
    }

    async fn find(&self, id: Uuid) -> CustomerInvoiceDetail {
        self.invoices.find(id).await.unwrap().unwrap()
    }

    async fn posted_invoice(
        &self,
        number: &str,
        issue: &StockIssueDetail,
        qty: &str,
    ) -> CustomerInvoiceDetail {
        let draft = self
            .draft_invoice(number, vec![self.goods(issue, qty)])
            .await;
        done(self.post(&draft).await)
    }

    async fn credit_note(
        &self,
        original: &CustomerInvoiceDetail,
        ret: &CustomerReturnDetail,
        number: &str,
        qty: &str,
    ) -> Write<CustomerInvoiceDetail> {
        let mut cn = self.new_invoice(CustomerInvoiceKind::CreditNote);
        cn.original_invoice_id = Some(original.invoice.id);
        cn.series = Some("1C26TAA".into());
        cn.number = Some(number.into());
        cn.lines = vec![self.credit(ret, qty)];
        self.create(cn).await
    }

    async fn receipt(&self, invoice: Uuid, amount: &str, status: &str) -> Uuid {
        let receipt: Uuid = sqlx::query_scalar(
            "INSERT INTO customer_receipts (receipt_number, customer_id, receipt_date, method, \
             amount, status, created_by, submitted_at, submitted_by, approved_at, approved_by) \
             VALUES ('PT-' || left(md5(random()::TEXT), 12), $1, $2, 'CASH', $3, $4::VARCHAR, $5, now(), \
             $5, CASE WHEN $4::VARCHAR = 'POSTED' THEN now() END, \
             CASE WHEN $4::VARCHAR = 'POSTED' THEN $6::UUID END) \
             RETURNING id",
        )
        .bind(self.customer)
        .bind(self.today)
        .bind(dec(amount))
        .bind(status)
        .bind(self.user)
        .bind(self.approver)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO customer_settlements (invoice_id, receipt_id, amount) VALUES ($1, $2, $3)",
        )
        .bind(invoice)
        .bind(receipt)
        .bind(dec(amount))
        .execute(&self.pool)
        .await
        .unwrap();
        receipt
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn invoicing_is_limited_to_what_was_issued(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed("10").await;
    let issue = fx.sold(&order, "10").await;

    let filter = InvoiceableFilter {
        customer_id: Some(fx.customer),
        q: None,
    };
    let open = fx.invoices.invoiceable(&filter, PAGE).await.unwrap();
    assert_eq!(open.total, 1);
    assert_eq!(open.items[0].remaining_qty, dec("10"));
    assert_eq!(open.items[0].unit_price, Some(dec("50000")));
    assert_eq!(open.items[0].vat_rate_pct, dec("10"));

    let mut prefilled = fx.new_invoice(CustomerInvoiceKind::Invoice);
    prefilled.issue_ids = vec![issue.issue.id];
    let first = done(fx.create(prefilled).await);
    assert!(first.invoice.invoice_number.starts_with("SI"));
    assert_eq!(first.invoice.currency, Currency::Vnd);
    assert_eq!(
        first.invoice.due_date,
        fx.today.checked_add_days(Days::new(30))
    );
    assert_eq!(first.lines.len(), 1);
    assert_eq!(first.lines[0].line_type, CustomerInvoiceLineType::Goods);
    assert_eq!(first.lines[0].qty, dec("10"));
    assert_eq!(first.lines[0].unit_price, dec("50000"));
    assert_eq!(first.invoice.total_amount, dec("550000"));
    assert_eq!(
        first.invoice.issue_numbers,
        vec![issue.issue.issue_number.clone()]
    );
    assert_eq!(
        first.invoice.so_numbers,
        vec![order.order.so_number.clone()]
    );

    let mut again = fx.new_invoice(CustomerInvoiceKind::Invoice);
    again.issue_ids = vec![issue.issue.id];
    assert_eq!(fx.create(again).await, Write::NothingToInvoice);
    let over = fx.draft_invoice_result(vec![fx.goods(&issue, "1")]).await;
    let Write::LinesRejected(rejected) = over else {
        panic!("{over:?}")
    };
    assert!(matches!(
        &rejected[0],
        (1, CustomerInvoiceLineRejection::OverInvoiced { remaining, .. }) if remaining.is_zero()
    ));

    let first = done(
        fx.invoices
            .update_line(
                first.invoice.id,
                first.lines[0].id,
                CustomerInvoiceLinePatch {
                    qty: Some(dec("6")),
                    ..Default::default()
                },
                &fx.actor,
            )
            .await
            .unwrap(),
    );
    assert_eq!(first.invoice.total_amount, dec("330000"));
    let open = fx.invoices.invoiceable(&filter, PAGE).await.unwrap();
    assert_eq!(open.items[0].invoiced_qty, dec("6"));
    assert_eq!(open.items[0].remaining_qty, dec("4"));

    let over = fx
        .draft_invoice_result(vec![fx.goods(&issue, "4.001")])
        .await;
    assert!(matches!(over, Write::LinesRejected(_)), "{over:?}");
    let second = fx
        .draft_invoice("0000002", vec![fx.goods(&issue, "4")])
        .await;
    assert_eq!(second.invoice.total_amount, dec("220000"));
    assert_eq!(
        fx.invoices.invoiceable(&filter, PAGE).await.unwrap().total,
        0
    );

    let dup = fx
        .invoices
        .add_line(second.invoice.id, fx.goods(&issue, "0.5"), &fx.actor)
        .await
        .unwrap();
    assert!(matches!(dup, Write::LinesRejected(_)), "{dup:?}");

    assert_eq!(fx.post(&first).await, Write::NumberRequired);
    let first = done(
        fx.invoices
            .update(
                first.invoice.id,
                first.invoice.revision,
                CustomerInvoicePatch {
                    number: Some(Some("0000001".into())),
                    ..Default::default()
                },
                &fx.actor,
            )
            .await
            .unwrap(),
    );
    assert_eq!(fx.post(&first).await, Write::NumberRequired);
    let first = done(
        fx.invoices
            .update(
                first.invoice.id,
                first.invoice.revision,
                CustomerInvoicePatch {
                    series: Some(Some("1C26TAA".into())),
                    ..Default::default()
                },
                &fx.actor,
            )
            .await
            .unwrap(),
    );
    let stale = fx
        .invoices
        .post(
            first.invoice.id,
            first.invoice.revision - 1,
            fx.user,
            &fx.actor,
        )
        .await
        .unwrap();
    assert_eq!(stale, Write::Stale);
    let first = done(fx.post(&first).await);
    assert_eq!(first.invoice.status, CustomerInvoiceStatus::Posted);
    let settlement = first.invoice.settlement.unwrap();
    assert_eq!(settlement.outstanding_amount, dec("330000"));
    assert_eq!(settlement.payment_status, InvoicePaymentStatus::Unpaid);
    let edit = fx
        .invoices
        .add_line(first.invoice.id, fx.goods(&issue, "1"), &fx.actor)
        .await
        .unwrap();
    assert_eq!(edit, Write::WrongStatus(CustomerInvoiceStatus::Posted));

    let filter = CustomerInvoiceFilter {
        status: Some(CustomerInvoiceStatus::Posted),
        ..Default::default()
    };
    let posted = fx.invoices.list(&filter, PAGE).await.unwrap();
    assert_eq!(posted.total, 1);
    assert_eq!(posted.items[0].id, first.invoice.id);

    assert_eq!(
        fx.issues
            .cancel(issue.issue.id, fx.user, "nhầm".into(), &fx.actor)
            .await
            .unwrap(),
        IssueWrite::HasCustomerInvoices(vec![
            first.invoice.invoice_number.clone(),
            second.invoice.invoice_number.clone(),
        ])
    );
    done(
        fx.invoices
            .delete(second.invoice.id, &fx.actor)
            .await
            .unwrap(),
    );
    done(fx.cancel(first.invoice.id).await);
    let cancelled = fx
        .issues
        .cancel(issue.issue.id, fx.user, "nhầm".into(), &fx.actor)
        .await
        .unwrap();
    assert!(matches!(cancelled, IssueWrite::Done(_)), "{cancelled:?}");
}

impl Fx {
    async fn draft_invoice_result(
        &self,
        lines: Vec<NewCustomerInvoiceLine>,
    ) -> Write<CustomerInvoiceDetail> {
        let mut invoice = self.new_invoice(CustomerInvoiceKind::Invoice);
        invoice.lines = lines;
        self.create(invoice).await
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn other_lines_and_wrong_targets(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed("10").await;
    let issue = fx.sold(&order, "10").await;
    let ret = fx.returned(&issue, "2").await;

    let fee = NewCustomerInvoiceLine {
        target: CustomerInvoiceLineTarget::Other {
            description: "Phí vận chuyển".into(),
        },
        qty: dec("1"),
        unit_price: Some(dec("30000")),
        vat_rate_pct: Some(dec("8")),
        notes: None,
    };
    let draft = fx
        .draft_invoice("0000009", vec![fx.goods(&issue, "2"), fee])
        .await;
    assert_eq!(draft.lines[1].line_type, CustomerInvoiceLineType::Other);

    let ids: Vec<Uuid> = draft.lines.iter().map(|l| l.id).collect();
    let flipped: Vec<Uuid> = ids.iter().rev().copied().collect();
    let Write::Done(moved) = fx
        .invoices
        .reorder_lines(draft.invoice.id, flipped.clone(), &fx.actor)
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
        fx.invoices
            .reorder_lines(draft.invoice.id, vec![ids[0]], &fx.actor)
            .await
            .unwrap(),
        Write::LinesChanged
    ));
    fx.invoices
        .reorder_lines(draft.invoice.id, ids, &fx.actor)
        .await
        .unwrap();
    assert_eq!(draft.invoice.subtotal, dec("130000"));
    assert_eq!(draft.invoice.tax_amount, dec("12400"));

    let wrong = fx.draft_invoice_result(vec![fx.credit(&ret, "1")]).await;
    assert_eq!(
        wrong,
        Write::LinesRejected(vec![(1, CustomerInvoiceLineRejection::WrongTarget)])
    );

    let mut other = fx.new_invoice(CustomerInvoiceKind::Invoice);
    other.customer_id = fx.other_customer;
    other.lines = vec![fx.goods(&issue, "1")];
    let rejected = fx.create(other).await;
    assert!(
        matches!(&rejected, Write::LinesRejected(r)
            if matches!(r[0].1, CustomerInvoiceLineRejection::OtherCustomer { .. })),
        "{rejected:?}"
    );

    let mut usd = fx.new_invoice(CustomerInvoiceKind::Invoice);
    usd.currency = Some(Currency::Usd);
    usd.exchange_rate = Some(dec("25000"));
    usd.lines = vec![fx.goods(&issue, "1")];
    let rejected = fx.create(usd).await;
    assert!(
        matches!(&rejected, Write::LinesRejected(r)
            if matches!(r[0].1, CustomerInvoiceLineRejection::CurrencyMismatch { .. })),
        "{rejected:?}"
    );

    let empty = done(
        fx.create(fx.new_invoice(CustomerInvoiceKind::Invoice))
            .await,
    );
    let empty = done(
        fx.invoices
            .update(
                empty.invoice.id,
                empty.invoice.revision,
                CustomerInvoicePatch {
                    series: Some(Some("1C26TAA".into())),
                    number: Some(Some("0000010".into())),
                    ..Default::default()
                },
                &fx.actor,
            )
            .await
            .unwrap(),
    );
    assert_eq!(fx.post(&empty).await, Write::NoLines);
    let amount = fx
        .invoices
        .update(
            empty.invoice.id,
            empty.invoice.revision,
            CustomerInvoicePatch {
                amount: Some(dec("5")),
                ..Default::default()
            },
            &fx.actor,
        )
        .await
        .unwrap();
    assert_eq!(amount, Write::WrongKind(CustomerInvoiceKind::Invoice));
}

#[sqlx::test(migrations = "./migrations")]
async fn series_and_number_are_unique_among_live_invoices(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let first = fx.draft_invoice("0000123", vec![]).await;
    let mut dup = fx.new_invoice(CustomerInvoiceKind::Invoice);
    dup.series = Some("1C26TAA".into());
    dup.number = Some("0000123".into());
    let err = fx.invoices.create(dup, &fx.actor).await.unwrap_err();
    assert!(
        matches!(&err, RepoError::UniqueViolation(c) if c == UIDX_CUSTOMER_INVOICES_SERIES_NUMBER),
        "{err:?}"
    );

    let mut other_series = fx.new_invoice(CustomerInvoiceKind::Invoice);
    other_series.series = Some("1C26TBB".into());
    other_series.number = Some("0000123".into());
    done(fx.create(other_series).await);

    done(
        fx.invoices
            .delete(first.invoice.id, &fx.actor)
            .await
            .unwrap(),
    );
    let reused = fx.draft_invoice("0000123", vec![]).await;
    assert_eq!(reused.invoice.number.as_deref(), Some("0000123"));
}

#[sqlx::test(migrations = "./migrations")]
async fn opening_balances_carry_old_debt(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let mut opening = fx.new_invoice(CustomerInvoiceKind::Opening);
    opening.invoice_date = NaiveDate::from_ymd_opt(2026, 6, 30).unwrap();
    opening.amount = Some(dec("1500000"));
    opening.notes = Some("Nợ cũ".into());
    let draft = done(fx.create(opening).await);
    assert!(draft.invoice.invoice_number.starts_with("AO"));
    assert_eq!(draft.invoice.total_amount, dec("1500000"));
    assert_eq!(draft.invoice.tax_amount, Decimal::ZERO);
    assert_eq!(draft.invoice.due_date, NaiveDate::from_ymd_opt(2026, 7, 30));
    assert!(draft.lines.is_empty());

    let line = fx
        .invoices
        .add_line(
            draft.invoice.id,
            NewCustomerInvoiceLine {
                target: CustomerInvoiceLineTarget::Other {
                    description: "x".into(),
                },
                qty: dec("1"),
                unit_price: Some(dec("1")),
                vat_rate_pct: None,
                notes: None,
            },
            &fx.actor,
        )
        .await
        .unwrap();
    assert_eq!(line, Write::WrongKind(CustomerInvoiceKind::Opening));

    let draft = done(
        fx.invoices
            .update(
                draft.invoice.id,
                draft.invoice.revision,
                CustomerInvoicePatch {
                    amount: Some(dec("2000000")),
                    due_date: Some(None),
                    ..Default::default()
                },
                &fx.actor,
            )
            .await
            .unwrap(),
    );
    assert_eq!(draft.invoice.total_amount, dec("2000000"));
    assert_eq!(draft.invoice.due_date, None);

    let posted = done(fx.post(&draft).await);
    assert_eq!(posted.invoice.status, CustomerInvoiceStatus::Posted);
    let settlement = posted.invoice.settlement.unwrap();
    assert_eq!(settlement.outstanding_amount, dec("2000000"));
    assert_eq!(settlement.payment_status, InvoicePaymentStatus::Unpaid);

    let mut usd = fx.new_invoice(CustomerInvoiceKind::Opening);
    usd.customer_id = fx.other_customer;
    usd.currency = Some(Currency::Usd);
    usd.exchange_rate = Some(dec("25000"));
    usd.amount = Some(dec("100"));
    let usd = done(fx.create(usd).await);
    assert_eq!(usd.invoice.total_amount_vnd, dec("2500000"));
    assert_eq!(usd.invoice.due_date, None);

    let filter = CustomerInvoiceFilter {
        kind: Some(CustomerInvoiceKind::Opening),
        payment_status: Some(InvoicePaymentStatus::Unpaid),
        ..Default::default()
    };
    let unpaid = fx.invoices.list(&filter, PAGE).await.unwrap();
    assert_eq!(unpaid.total, 1);
    assert_eq!(unpaid.items[0].id, posted.invoice.id);

    done(fx.cancel(posted.invoice.id).await);
    let cancelled = fx.find(posted.invoice.id).await;
    assert_eq!(cancelled.invoice.status, CustomerInvoiceStatus::Cancelled);
    assert_eq!(cancelled.invoice.cancel_reason.as_deref(), Some("Lập sai"));
}

#[sqlx::test(migrations = "./migrations")]
async fn credit_notes_follow_returns_and_settle_the_original(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed("10").await;
    let issue = fx.sold(&order, "10").await;
    let ret = fx.returned(&issue, "4").await;

    let draft_original = fx
        .draft_invoice("0000001", vec![fx.goods(&issue, "6")])
        .await;
    assert_eq!(
        fx.credit_note(&draft_original, &ret, "0000002", "1").await,
        Write::OriginalNotPosted(CustomerInvoiceStatus::Draft)
    );
    let original = done(fx.post(&draft_original).await);

    let creditable = done(fx.invoices.creditable(original.invoice.id).await.unwrap());
    assert_eq!(creditable.len(), 1);
    assert_eq!(creditable[0].returned_qty, dec("4"));
    assert_eq!(creditable[0].remaining_qty, dec("4"));
    assert_eq!(creditable[0].unit_price, dec("50000"));
    assert_eq!(creditable[0].vat_rate_pct, dec("10"));

    let mut other = fx.new_invoice(CustomerInvoiceKind::CreditNote);
    other.customer_id = fx.other_customer;
    other.original_invoice_id = Some(original.invoice.id);
    assert_eq!(fx.create(other).await, Write::OriginalOtherCustomer);
    let mut rate = fx.new_invoice(CustomerInvoiceKind::CreditNote);
    rate.original_invoice_id = Some(original.invoice.id);
    rate.currency = Some(Currency::Usd);
    rate.exchange_rate = Some(dec("25000"));
    assert!(matches!(
        fx.create(rate).await,
        Write::OriginalCurrency { .. }
    ));

    let mut prefilled = fx.new_invoice(CustomerInvoiceKind::CreditNote);
    prefilled.original_invoice_id = Some(original.invoice.id);
    prefilled.series = Some("1C26TAA".into());
    prefilled.number = Some("0000002".into());
    prefilled.return_ids = vec![ret.header.id];
    let cn = done(fx.create(prefilled).await);
    assert!(cn.invoice.invoice_number.starts_with("CN"));
    assert_eq!(cn.invoice.due_date, None);
    assert_eq!(cn.lines[0].qty, dec("4"));
    assert_eq!(cn.invoice.total_amount, dec("220000"));
    assert_eq!(
        cn.invoice.return_numbers,
        vec![ret.header.return_number.clone()]
    );

    let over = fx.credit_note(&original, &ret, "0000003", "0.5").await;
    assert!(
        matches!(&over, Write::LinesRejected(r)
            if matches!(r[0].1, CustomerInvoiceLineRejection::OverCredited { .. })),
        "{over:?}"
    );

    let cn = done(fx.post(&cn).await);
    assert_eq!(cn.invoice.applied_amount, Some(dec("220000")));
    assert_eq!(cn.invoice.unapplied_amount(), Some(Decimal::ZERO));
    assert_eq!(cn.settlements.len(), 1);
    assert_eq!(
        cn.settlements[0].source_kind,
        SettlementSourceKind::CreditNote
    );
    assert_eq!(cn.settlements[0].target.id, original.invoice.id);
    assert_eq!(cn.settlements[0].amount, dec("220000"));

    let original_now = fx.find(original.invoice.id).await;
    let settlement = original_now.invoice.settlement.unwrap();
    assert_eq!(settlement.paid_amount, dec("220000"));
    assert_eq!(settlement.outstanding_amount, dec("110000"));
    assert_eq!(settlement.payment_status, InvoicePaymentStatus::Partial);
    assert_eq!(original_now.settlements.len(), 1);
    assert_eq!(original_now.settlements[0].source_id, cn.invoice.id);

    assert_eq!(
        fx.cancel(original.invoice.id).await,
        Write::HasCreditNotes(vec![cn.invoice.invoice_number.clone()])
    );
    assert_eq!(
        fx.returns
            .cancel(ret.header.id, fx.user, "nhầm".into(), &fx.actor)
            .await
            .unwrap(),
        ReturnWrite::HasCreditNotes(vec![cn.invoice.invoice_number.clone()])
    );

    let cancelled = done(fx.cancel(cn.invoice.id).await);
    assert_eq!(cancelled.invoice.status, CustomerInvoiceStatus::Cancelled);
    assert!(cancelled.settlements.is_empty());
    let original_now = fx.find(original.invoice.id).await;
    assert_eq!(
        original_now.invoice.settlement.unwrap().outstanding_amount,
        dec("330000")
    );
    let creditable = done(fx.invoices.creditable(original.invoice.id).await.unwrap());
    assert_eq!(creditable[0].remaining_qty, dec("4"));

    let cancelled = fx
        .returns
        .cancel(ret.header.id, fx.user, "nhầm".into(), &fx.actor)
        .await
        .unwrap();
    assert!(matches!(cancelled, ReturnWrite::Done(_)), "{cancelled:?}");
    done(fx.cancel(original.invoice.id).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn credit_is_capped_by_what_the_original_invoiced(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed("10").await;
    let issue = fx.sold(&order, "10").await;
    let ret = fx.returned(&issue, "5").await;
    let original = fx.posted_invoice("0000001", &issue, "3").await;

    let creditable = done(fx.invoices.creditable(original.invoice.id).await.unwrap());
    assert_eq!(creditable[0].remaining_qty, dec("3"));
    let over = fx.credit_note(&original, &ret, "0000002", "3.5").await;
    assert!(
        matches!(&over, Write::LinesRejected(r)
            if matches!(&r[0].1, CustomerInvoiceLineRejection::OverCredited { remaining, .. }
                if *remaining == dec("3"))),
        "{over:?}"
    );
    let cn = done(fx.credit_note(&original, &ret, "0000002", "3").await);
    assert_eq!(cn.invoice.total_amount, dec("165000"));
}

#[sqlx::test(migrations = "./migrations")]
async fn receipts_block_cancelling_and_credit_notes_settle_other_debts(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let order = fx.confirmed("10").await;
    let issue = fx.sold(&order, "10").await;
    let ret = fx.returned(&issue, "4").await;
    let original = fx.posted_invoice("0000001", &issue, "10").await;

    let mut opening = fx.new_invoice(CustomerInvoiceKind::Opening);
    opening.amount = Some(dec("300000"));
    let opening = done(fx.post(&done(fx.create(opening).await)).await);

    let pending = fx
        .receipt(opening.invoice.id, "1000", "PENDING_APPROVAL")
        .await;
    let blocked = fx.cancel(opening.invoice.id).await;
    assert!(
        matches!(&blocked, Write::HasReceipts(n) if n.len() == 1),
        "{blocked:?}"
    );
    sqlx::query("DELETE FROM customer_settlements WHERE receipt_id = $1")
        .bind(pending)
        .execute(&fx.pool)
        .await
        .unwrap();

    fx.receipt(original.invoice.id, "500000", "POSTED").await;
    let original_now = fx.find(original.invoice.id).await;
    let settlement = original_now.invoice.settlement.unwrap();
    assert_eq!(settlement.outstanding_amount, dec("50000"));
    assert_eq!(
        original_now.settlements[0].source_kind,
        SettlementSourceKind::Receipt
    );
    assert!(matches!(
        fx.cancel(original.invoice.id).await,
        Write::HasReceipts(_)
    ));

    let cn = done(fx.credit_note(&original, &ret, "0000002", "4").await);
    let cn = done(fx.post(&cn).await);
    assert_eq!(cn.invoice.applied_amount, Some(dec("50000")));
    assert_eq!(cn.invoice.unapplied_amount(), Some(dec("170000")));
    let original_now = fx.find(original.invoice.id).await;
    assert_eq!(
        original_now.invoice.settlement.unwrap().payment_status,
        InvoicePaymentStatus::Paid
    );

    let settle = |allocations: Vec<NewSettlement>, revision: i32| {
        let fx = &fx;
        let id = cn.invoice.id;
        async move {
            fx.invoices
                .settle(id, revision, allocations, &fx.actor)
                .await
                .unwrap()
        }
    };
    let revision = cn.invoice.revision;
    assert_eq!(
        settle(
            vec![NewSettlement {
                invoice_id: opening.invoice.id,
                amount: dec("200000"),
            }],
            revision
        )
        .await,
        Write::SettlementsExceed {
            requested: dec("200000"),
            available: dec("170000"),
        }
    );
    let rejected = settle(
        vec![
            NewSettlement {
                invoice_id: original.invoice.id,
                amount: dec("1"),
            },
            NewSettlement {
                invoice_id: cn.invoice.id,
                amount: dec("1"),
            },
        ],
        revision,
    )
    .await;
    let Write::SettlementsRejected(rejected) = rejected else {
        panic!("{rejected:?}")
    };
    assert!(matches!(
        rejected[0],
        (1, SettlementRejection::OverOutstanding { .. })
    ));
    assert!(matches!(
        rejected[1],
        (2, SettlementRejection::NotDebt { .. })
    ));
    assert_eq!(
        settle(
            vec![NewSettlement {
                invoice_id: opening.invoice.id,
                amount: dec("1"),
            }],
            revision - 1
        )
        .await,
        Write::Stale
    );

    let settled = done(
        settle(
            vec![NewSettlement {
                invoice_id: opening.invoice.id,
                amount: dec("170000"),
            }],
            revision,
        )
        .await,
    );
    assert_eq!(settled.invoice.unapplied_amount(), Some(Decimal::ZERO));
    assert_eq!(settled.settlements.len(), 2);
    let opening_now = fx.find(opening.invoice.id).await;
    assert_eq!(
        opening_now.invoice.settlement.unwrap().outstanding_amount,
        dec("130000")
    );
    assert_eq!(
        fx.cancel(opening.invoice.id).await,
        Write::HasCreditNotes(vec![cn.invoice.invoice_number.clone()])
    );

    done(fx.cancel(cn.invoice.id).await);
    let opening_now = fx.find(opening.invoice.id).await;
    assert_eq!(
        opening_now.invoice.settlement.unwrap().outstanding_amount,
        dec("300000")
    );
    done(fx.cancel(opening.invoice.id).await);
}
