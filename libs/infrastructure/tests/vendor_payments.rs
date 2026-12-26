use chrono::{Duration, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        document_event::{DocumentAction, DocumentEventRecord},
        notification::{NotificationEntity, NotificationType},
        payable::{InvoicePaymentStatus, PayableAmounts},
        scheduled_job::vn_date,
        vendor_invoice::InvoiceStatus,
        vendor_payment::{PaymentMethod, PaymentStatus, VendorPaymentDetail},
    },
    outbox::CreateNotificationJob,
    pagination::PageRequest,
    repositories::{
        notification::{NotificationDispatchRepo, NotificationFacts},
        payable::{PayableInvoiceFilter, PayableRepo},
        scheduled_job::ScheduledJobRepo,
        vendor_invoice::{InvoiceWrite, VendorInvoiceFilter, VendorInvoiceRepo},
        vendor_payment::{
            AllocationRejection, NewAllocation, NewVendorPayment, PaymentWrite,
            VendorPaymentFilter, VendorPaymentPatch, VendorPaymentRepo,
        },
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        purchasing::{
            payable::PgPayableRepo, vendor_invoice::PgVendorInvoiceRepo,
            vendor_payment::PgVendorPaymentRepo,
        },
        scheduled_job::PgScheduledJobRepo,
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

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

fn pay(invoice_id: Uuid, amount: &str) -> NewAllocation {
    NewAllocation {
        invoice_id,
        amount: dec(amount),
    }
}

fn done<T: std::fmt::Debug>(w: PaymentWrite<T>) -> T {
    match w {
        PaymentWrite::Done(v) => v,
        other => panic!("cần Done, nhận {other:?}"),
    }
}

fn rejected<T: std::fmt::Debug>(w: PaymentWrite<T>) -> Vec<(i32, AllocationRejection)> {
    match w {
        PaymentWrite::AllocationsRejected(r) => r,
        other => panic!("cần AllocationsRejected, nhận {other:?}"),
    }
}

struct Fx {
    pool: PgPool,
    repo: PgVendorPaymentRepo,
    invoices: PgVendorInvoiceRepo,
    payables: PgPayableRepo,
    maker: Uuid,
    sender: Uuid,
    approver: Uuid,
    v1: Uuid,
    v2: Uuid,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let mut users = Vec::new();
        for name in ["lap", "gui", "duyet"] {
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
        let mut vendors = Vec::new();
        for code in ["V1", "V2"] {
            vendors.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO vendors (code, name) VALUES ($1, 'NCC ' || $1) RETURNING id",
                )
                .bind(code)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        Self {
            repo: PgVendorPaymentRepo::new(pool.clone()),
            invoices: PgVendorInvoiceRepo::new(pool.clone(), 0, 0),
            payables: PgPayableRepo::new(pool.clone()),
            pool,
            maker: users[0],
            sender: users[1],
            approver: users[2],
            v1: vendors[0],
            v2: vendors[1],
        }
    }

    async fn invoice_in(
        &self,
        vendor: Uuid,
        number: &str,
        total: &str,
        currency: Currency,
        date: NaiveDate,
        due: Option<NaiveDate>,
    ) -> Uuid {
        let rate = if currency == Currency::Vnd {
            "1"
        } else {
            "25000"
        };
        sqlx::query_scalar(
            "INSERT INTO vendor_invoices (invoice_number, vendor_id, number, invoice_date, \
             due_date, currency, exchange_rate, subtotal, status, match_status, created_by, \
             submitted_at, submitted_by, posted_at, posted_by) \
             VALUES ('VI-' || $1, $2, $1, $3, $4, $5, $6::NUMERIC, $7::NUMERIC, 'POSTED', \
                     'MATCHED', $8, now(), $8, now(), $8) RETURNING id",
        )
        .bind(number)
        .bind(vendor)
        .bind(date)
        .bind(due)
        .bind(currency.as_str())
        .bind(rate)
        .bind(total)
        .bind(self.maker)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn invoice(&self, vendor: Uuid, number: &str, total: &str) -> Uuid {
        self.invoice_in(vendor, number, total, Currency::Vnd, day(11, 1), None)
            .await
    }

    fn payment(&self, amount: &str, allocations: Vec<NewAllocation>) -> NewVendorPayment {
        NewVendorPayment {
            vendor_id: self.v1,
            payment_date: day(12, 5),
            method: PaymentMethod::BankTransfer,
            reference_no: None,
            currency: Currency::Vnd,
            exchange_rate: Decimal::ONE,
            amount: dec(amount),
            notes: None,
            created_by: self.maker,
            allocations,
        }
    }

    async fn create(&self, payment: NewVendorPayment) -> PaymentWrite<VendorPaymentDetail> {
        self.repo
            .create(payment, &self.maker.to_string())
            .await
            .unwrap()
    }

    async fn submit(&self, id: Uuid, revision: i32) -> PaymentWrite<VendorPaymentDetail> {
        self.repo
            .submit(id, revision, self.sender, &self.sender.to_string())
            .await
            .unwrap()
    }

    async fn approve(
        &self,
        id: Uuid,
        revision: i32,
        user: Uuid,
    ) -> PaymentWrite<VendorPaymentDetail> {
        self.repo
            .approve(id, revision, user, &user.to_string())
            .await
            .unwrap()
    }

    async fn cancel(&self, id: Uuid) -> PaymentWrite<VendorPaymentDetail> {
        self.repo
            .cancel(
                id,
                self.approver,
                "chi nhầm".into(),
                &self.approver.to_string(),
            )
            .await
            .unwrap()
    }

    async fn pending(&self, payment: NewVendorPayment) -> VendorPaymentDetail {
        let d = done(self.create(payment).await);
        done(self.submit(d.payment.id, d.payment.revision).await)
    }

    async fn posted(&self, payment: NewVendorPayment) -> VendorPaymentDetail {
        let d = self.pending(payment).await;
        done(
            self.approve(d.payment.id, d.payment.revision, self.approver)
                .await,
        )
    }

    async fn settlement(&self, invoice: Uuid) -> (Decimal, Decimal, InvoicePaymentStatus) {
        let s = self
            .invoices
            .find(invoice)
            .await
            .unwrap()
            .unwrap()
            .invoice
            .settlement
            .unwrap();
        (s.paid_amount, s.outstanding_amount, s.payment_status)
    }

    async fn cancel_invoice(
        &self,
        id: Uuid,
    ) -> InvoiceWrite<domain::entities::vendor_invoice::VendorInvoiceDetail> {
        self.invoices
            .cancel(
                id,
                self.approver,
                "sai hoá đơn".into(),
                &self.approver.to_string(),
            )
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

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn payment_goes_from_draft_to_posted_and_cancel_restores_the_debt(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let invoice = fx.invoice(fx.v1, "A1", "1000").await;

    let draft = done(
        fx.create(fx.payment("700", vec![pay(invoice, "600")]))
            .await,
    );
    let id = draft.payment.id;
    assert!(draft.payment.payment_number.starts_with("VP"));
    assert_eq!(draft.payment.status, PaymentStatus::Draft);
    assert_eq!(draft.payment.allocated_amount, dec("600"));
    assert_eq!(draft.payment.unallocated_amount(), dec("100"));
    assert_eq!(draft.allocations[0].invoice_outstanding, dec("1000"));
    assert_eq!(
        fx.settlement(invoice).await,
        (dec("0"), dec("1000"), InvoicePaymentStatus::Unpaid)
    );

    let stale = fx.submit(id, draft.payment.revision + 1).await;
    assert_eq!(stale, PaymentWrite::Stale);
    let sent = done(fx.submit(id, draft.payment.revision).await);
    assert_eq!(sent.payment.status, PaymentStatus::PendingApproval);
    assert_eq!(sent.payment.submitted_by.as_ref().unwrap().id, fx.sender);

    let back = done(
        fx.repo
            .reject(
                id,
                fx.approver,
                "sai số tiền".into(),
                &fx.approver.to_string(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(back.payment.status, PaymentStatus::Draft);
    assert_eq!(back.payment.reject_reason.as_deref(), Some("sai số tiền"));

    let edited = done(
        fx.repo
            .update(
                id,
                back.payment.revision,
                VendorPaymentPatch {
                    amount: Some(dec("600")),
                    ..Default::default()
                },
                &fx.maker.to_string(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        fx.submit(id, back.payment.revision).await,
        PaymentWrite::Stale
    );
    let sent = done(fx.submit(id, edited.payment.revision).await);

    for user in [fx.maker, fx.sender] {
        assert_eq!(
            fx.approve(id, sent.payment.revision, user).await,
            PaymentWrite::SelfApproval
        );
    }
    assert_eq!(
        fx.approve(id, sent.payment.revision - 1, fx.approver).await,
        PaymentWrite::Stale
    );
    let posted = done(fx.approve(id, sent.payment.revision, fx.approver).await);
    assert_eq!(
        trail(&posted.events),
        [
            (DocumentAction::Submit, None, fx.sender),
            (
                DocumentAction::Reject,
                Some("sai số tiền".into()),
                fx.approver
            ),
            (DocumentAction::Submit, None, fx.sender),
            (DocumentAction::Approve, None, fx.approver),
        ]
    );
    assert_eq!(posted.payment.status, PaymentStatus::Posted);
    assert_eq!(posted.allocations[0].invoice_outstanding, dec("400"));
    assert_eq!(
        fx.settlement(invoice).await,
        (dec("600"), dec("400"), InvoicePaymentStatus::Partial)
    );
    assert_eq!(
        fx.repo.delete(id, "SYSTEM").await.unwrap(),
        PaymentWrite::WrongStatus(PaymentStatus::Posted)
    );

    let cancelled = done(fx.cancel(id).await);
    assert_eq!(cancelled.payment.status, PaymentStatus::Cancelled);
    assert_eq!(cancelled.payment.cancel_reason.as_deref(), Some("chi nhầm"));
    assert_eq!(
        fx.settlement(invoice).await,
        (dec("0"), dec("1000"), InvoicePaymentStatus::Unpaid)
    );
    assert_eq!(
        fx.cancel(id).await,
        PaymentWrite::WrongStatus(PaymentStatus::Cancelled)
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn partial_payments_add_up_and_filters_follow(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let yesterday = vn_date(Utc::now()) - Duration::days(1);
    let today = vn_date(Utc::now());
    let late = fx
        .invoice_in(
            fx.v1,
            "A1",
            "1000",
            Currency::Vnd,
            day(1, 1),
            Some(yesterday),
        )
        .await;
    let due_today = fx
        .invoice_in(fx.v1, "A2", "500", Currency::Vnd, day(1, 1), Some(today))
        .await;
    fx.posted(fx.payment("300", vec![pay(late, "300")])).await;
    fx.posted(fx.payment("200", vec![pay(late, "200")])).await;
    assert_eq!(
        fx.settlement(late).await,
        (dec("500"), dec("500"), InvoicePaymentStatus::Partial)
    );
    let over = rejected(
        fx.create(fx.payment("600", vec![pay(late, "500.01")]))
            .await,
    );
    assert_eq!(
        over,
        [(
            1,
            AllocationRejection::OverOutstanding {
                invoice_number: "VI-A1".into(),
                outstanding: dec("500"),
            }
        )]
    );

    let listed = async |status, overdue| -> Vec<Uuid> {
        fx.invoices
            .list(
                &VendorInvoiceFilter {
                    payment_status: status,
                    overdue,
                    ..Default::default()
                },
                PAGE,
            )
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|i| i.id)
            .collect()
    };
    assert_eq!(
        listed(Some(InvoicePaymentStatus::Partial), None).await,
        [late]
    );
    assert_eq!(
        listed(Some(InvoicePaymentStatus::Unpaid), None).await,
        [due_today]
    );
    assert_eq!(listed(None, Some(true)).await, [late]);
    assert_eq!(listed(None, Some(false)).await, [due_today]);

    fx.posted(fx.payment("500", vec![pay(late, "500")])).await;
    assert_eq!(
        fx.settlement(late).await,
        (dec("1000"), dec("0"), InvoicePaymentStatus::Paid)
    );
    assert_eq!(listed(Some(InvoicePaymentStatus::Paid), None).await, [late]);
    assert!(listed(None, Some(true)).await.is_empty());
    assert_eq!(fx.repo.for_invoice(late).await.unwrap().unwrap().len(), 3);
    assert!(fx.repo.for_invoice(Uuid::now_v7()).await.unwrap().is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn concurrent_approvals_cannot_overpay_an_invoice(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let a = fx.invoice(fx.v1, "A1", "1000").await;
    let b = fx.invoice(fx.v1, "A2", "1000").await;
    let first = fx
        .pending(fx.payment("1400", vec![pay(a, "700"), pay(b, "700")]))
        .await;
    let second = fx
        .pending(fx.payment("1400", vec![pay(b, "700"), pay(a, "700")]))
        .await;
    let (x, y) = tokio::join!(
        fx.approve(first.payment.id, first.payment.revision, fx.approver),
        fx.approve(second.payment.id, second.payment.revision, fx.approver)
    );
    let (won, lost) = match (&x, &y) {
        (PaymentWrite::Done(_), _) => (x, y),
        _ => (y, x),
    };
    done(won);
    assert_eq!(rejected(lost).len(), 2);
    for invoice in [a, b] {
        assert_eq!(fx.settlement(invoice).await.1, dec("300"));
    }

    let open = fx.invoice(fx.v1, "A3", "100").await;
    let waiting = done(fx.create(fx.payment("100", vec![pay(open, "100")])).await);
    let (sent, cancelled) = tokio::join!(
        fx.submit(waiting.payment.id, waiting.payment.revision),
        fx.cancel_invoice(open)
    );
    match (sent, cancelled) {
        (PaymentWrite::Done(_), InvoiceWrite::HasPayments(numbers)) => {
            assert_eq!(numbers, [waiting.payment.payment_number]);
        }
        (PaymentWrite::AllocationsRejected(r), InvoiceWrite::Done(_)) => {
            assert!(matches!(
                r[0].1,
                AllocationRejection::NotPosted {
                    status: InvoiceStatus::Cancelled,
                    ..
                }
            ));
        }
        other => panic!("hoá đơn và phiếu chi không khớp nhau: {other:?}"),
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn allocations_must_match_vendor_currency_status_and_amount(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let mine = fx.invoice(fx.v1, "A1", "1000").await;
    let other = fx.invoice(fx.v2, "B1", "1000").await;
    let usd = fx
        .invoice_in(fx.v1, "A2", "100", Currency::Usd, day(11, 1), None)
        .await;
    let missing = Uuid::now_v7();
    let gone = fx.invoice(fx.v1, "A3", "10").await;
    assert!(matches!(
        fx.cancel_invoice(gone).await,
        InvoiceWrite::Done(_)
    ));

    let r = rejected(
        fx.create(fx.payment(
            "100",
            vec![
                pay(mine, "1"),
                pay(other, "1"),
                pay(usd, "1"),
                pay(missing, "1"),
                pay(gone, "1"),
                pay(mine, "1"),
            ],
        ))
        .await,
    );
    assert_eq!(
        r,
        [
            (
                2,
                AllocationRejection::OtherVendor {
                    invoice_number: "VI-B1".into()
                }
            ),
            (
                3,
                AllocationRejection::CurrencyMismatch {
                    invoice_number: "VI-A2".into(),
                    currency: Currency::Usd
                }
            ),
            (4, AllocationRejection::InvoiceNotFound),
            (
                5,
                AllocationRejection::NotPosted {
                    invoice_number: "VI-A3".into(),
                    status: InvoiceStatus::Cancelled
                }
            ),
            (
                6,
                AllocationRejection::Duplicate {
                    invoice_number: "VI-A1".into()
                }
            ),
        ]
    );
    assert_eq!(
        fx.create(fx.payment("100", vec![pay(mine, "100.5")])).await,
        PaymentWrite::AllocationsExceedAmount {
            requested: dec("100.5"),
            available: dec("100")
        }
    );

    let draft = done(fx.create(fx.payment("100", vec![pay(mine, "60")])).await);
    let id = draft.payment.id;
    let patch = |amount: Option<&str>, currency: Option<Currency>| VendorPaymentPatch {
        amount: amount.map(dec),
        currency,
        ..Default::default()
    };
    let update = async |revision, patch| {
        fx.repo
            .update(id, revision, patch, &fx.maker.to_string())
            .await
            .unwrap()
    };
    assert_eq!(
        update(draft.payment.revision, patch(Some("59"), None)).await,
        PaymentWrite::AmountBelowAllocated {
            allocated: dec("60")
        }
    );
    assert_eq!(
        update(draft.payment.revision, patch(None, Some(Currency::Usd))).await,
        PaymentWrite::CurrencyLocked
    );
    let cleared = done(
        fx.repo
            .replace_allocations(id, draft.payment.revision, vec![], "SYSTEM")
            .await
            .unwrap(),
    );
    assert!(cleared.allocations.is_empty());
    assert_eq!(cleared.payment.allocated_amount, Decimal::ZERO);
    assert!(cleared.payment.revision > draft.payment.revision);
    assert_eq!(
        update(cleared.payment.revision, patch(None, Some(Currency::Usd))).await,
        PaymentWrite::ExchangeRateRequired
    );
    let usd_payment = done(
        update(
            cleared.payment.revision,
            VendorPaymentPatch {
                currency: Some(Currency::Usd),
                exchange_rate: Some(dec("25100")),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(usd_payment.payment.amount_vnd, dec("2510000"));
    let usd_payment = done(
        fx.repo
            .replace_allocations(
                id,
                usd_payment.payment.revision,
                vec![pay(usd, "100")],
                "SYSTEM",
            )
            .await
            .unwrap(),
    );
    assert_eq!(usd_payment.payment.unallocated_amount(), Decimal::ZERO);
    assert_eq!(
        fx.repo.delete(id, "SYSTEM").await.unwrap(),
        PaymentWrite::Done(())
    );
    assert!(fx.repo.find(id).await.unwrap().is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn advance_is_allocated_later_and_blocks_invoice_cancel(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let advance = fx.posted(fx.payment("1000", vec![])).await;
    let id = advance.payment.id;
    assert_eq!(advance.payment.unallocated_amount(), dec("1000"));
    let unallocated = async || {
        fx.repo
            .list(
                &VendorPaymentFilter {
                    has_unallocated: Some(true),
                    ..Default::default()
                },
                PAGE,
            )
            .await
            .unwrap()
            .total
    };
    assert_eq!(unallocated().await, 1);

    let invoice = fx.invoice(fx.v1, "A1", "1200").await;
    let add = async |revision, amount: &str| {
        fx.repo
            .add_allocations(id, revision, vec![pay(invoice, amount)], "SYSTEM")
            .await
            .unwrap()
    };
    assert_eq!(
        add(advance.payment.revision, "1000.01").await,
        PaymentWrite::AllocationsExceedAmount {
            requested: dec("1000.01"),
            available: dec("1000")
        }
    );
    let part = done(add(advance.payment.revision, "400").await);
    assert_eq!(
        add(advance.payment.revision, "400").await,
        PaymentWrite::Stale
    );
    let full = done(add(part.payment.revision, "600").await);
    assert_eq!(full.allocations.len(), 1);
    assert_eq!(full.allocations[0].amount, dec("1000"));
    assert_eq!(full.payment.unallocated_amount(), Decimal::ZERO);
    assert_eq!(unallocated().await, 0);
    assert_eq!(fx.settlement(invoice).await.1, dec("200"));

    match fx.cancel_invoice(invoice).await {
        InvoiceWrite::HasPayments(numbers) => {
            assert_eq!(numbers, [full.payment.payment_number]);
        }
        other => panic!("phải chặn huỷ hoá đơn đã trả: {other:?}"),
    }
    done(fx.cancel(id).await);
    assert!(matches!(
        fx.cancel_invoice(invoice).await,
        InvoiceWrite::Done(_)
    ));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn aging_buckets_and_as_of_follow_dates(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let as_of = day(12, 5);
    let cases = [
        ("D0", 0, "1"),
        ("D1", 1, "10"),
        ("D30", 30, "20"),
        ("D31", 31, "100"),
        ("D60", 60, "200"),
        ("D61", 61, "1000"),
        ("D90", 90, "2000"),
        ("D91", 91, "10000"),
    ];
    let mut ids = Vec::new();
    for (number, late, total) in cases {
        ids.push(
            fx.invoice_in(
                fx.v1,
                number,
                total,
                Currency::Vnd,
                day(1, 1),
                Some(as_of - Duration::days(late)),
            )
            .await,
        );
    }
    fx.invoice_in(fx.v1, "NODUE", "5", Currency::Vnd, day(1, 1), None)
        .await;
    fx.invoice_in(fx.v1, "USD", "7", Currency::Usd, as_of, None)
        .await;
    let future = fx
        .invoice_in(
            fx.v2,
            "LATER",
            "50",
            Currency::Vnd,
            as_of + Duration::days(1),
            None,
        )
        .await;
    fx.posted(fx.payment("30", vec![pay(ids[7], "10")])).await;

    let summary = async |date, q: Option<&str>| fx.payables.summary(date, q).await.unwrap();
    let rows = summary(as_of, None).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].currency, Currency::Vnd);
    assert_eq!(
        rows[0].amounts,
        PayableAmounts {
            outstanding: dec("13326"),
            not_due: dec("1"),
            overdue_1_30: dec("30"),
            overdue_31_60: dec("300"),
            overdue_61_90: dec("3000"),
            overdue_over_90: dec("9990"),
            no_due_date: dec("5"),
            advance: dec("20"),
        }
    );
    assert_eq!(rows[0].amounts.net(), dec("13306"));
    assert_eq!(rows[1].currency, Currency::Usd);
    assert_eq!(rows[1].amounts.outstanding, dec("7"));

    let before = summary(as_of - Duration::days(1), None).await;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].amounts.outstanding, dec("13336"));
    assert_eq!(before[0].amounts.advance, Decimal::ZERO);
    assert_eq!(before[0].amounts.not_due, dec("11"));
    let after = summary(as_of + Duration::days(1), Some("v2")).await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].amounts.outstanding, dec("50"));
    assert!(summary(as_of, Some("%")).await.is_empty());

    let filter = PayableInvoiceFilter {
        as_of,
        q: None,
        vendor_id: Some(fx.v1),
        currency: Some(Currency::Vnd),
        overdue: Some(true),
        due_to: None,
        sort: vec![],
    };
    let overdue = fx.payables.invoices(&filter, PAGE).await.unwrap();
    assert_eq!(overdue.total, 7);
    let oldest = overdue.items.iter().find(|i| i.id == ids[7]).unwrap();
    assert_eq!(oldest.outstanding_amount, dec("9990"));
    assert_eq!(oldest.days_overdue, Some(91));
    let open = fx
        .payables
        .invoices(
            &PayableInvoiceFilter {
                vendor_id: None,
                currency: None,
                overdue: Some(false),
                ..filter
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(open.total, 3);
    assert!(open.items.iter().all(|i| i.id != future));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn notices_for_approval_and_due_invoices(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let notices = PgNotificationRepo::new(pool.clone());
    let today = vn_date(Utc::now());
    let digest = async || {
        notices
            .facts(
                NotificationType::VendorInvoiceDueDigest,
                NotificationEntity::Payable,
                Uuid::now_v7(),
            )
            .await
            .unwrap()
    };
    assert!(digest().await.is_none());
    let mut invoices = Vec::new();
    for (number, days) in [("LATE", -1), ("NOW", 0), ("SOON", 7), ("FAR", 8)] {
        invoices.push(
            fx.invoice_in(
                fx.v1,
                number,
                "100",
                Currency::Vnd,
                day(1, 1),
                Some(today + Duration::days(days)),
            )
            .await,
        );
    }
    let Some(NotificationFacts::VendorInvoiceDueDigest(d)) = digest().await else {
        panic!("phải có dữ kiện hoá đơn đến hạn");
    };
    assert_eq!((d.overdue.count, d.due_soon.count), (1, 2));
    assert_eq!(d.overdue.invoices[0].invoice_number, "VI-LATE");
    assert_eq!(d.due_soon.totals, [(Currency::Vnd, dec("200"))]);

    let jobs = PgScheduledJobRepo::new(pool.clone());
    let (a, b) = tokio::join!(
        jobs.start_vendor_invoice_due_digest(today),
        jobs.start_vendor_invoice_due_digest(today)
    );
    assert_eq!([a.unwrap(), b.unwrap()].iter().filter(|x| **x).count(), 1);

    let sent = fx
        .pending(fx.payment("80", vec![pay(invoices[0], "50")]))
        .await;
    let id = sent.payment.id;
    let queued: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT payload FROM outbox_events WHERE topic = 'notification.create' ORDER BY created_at",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let queued: Vec<CreateNotificationJob> = queued
        .into_iter()
        .map(|p| serde_json::from_value(p).unwrap())
        .collect();
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].kind, NotificationType::VendorInvoiceDueDigest);
    assert_eq!(queued[0].entity_type, NotificationEntity::Payable);
    assert_eq!(
        queued[1].kind,
        NotificationType::VendorPaymentPendingApproval
    );
    assert_eq!(queued[1].entity_id, id);
    assert_eq!(queued[1].actor_id, Some(fx.sender));

    let facts = async || {
        notices
            .facts(
                NotificationType::VendorPaymentPendingApproval,
                NotificationEntity::VendorPayment,
                id,
            )
            .await
            .unwrap()
    };
    let Some(NotificationFacts::VendorPaymentPendingApproval(f)) = facts().await else {
        panic!("phải có dữ kiện phiếu chi");
    };
    assert_eq!(f.payment_number, sent.payment.payment_number);
    assert_eq!((f.amount, f.allocated_amount), (dec("80"), dec("50")));
    assert_eq!(f.submitted_by.as_deref(), Some("gui"));
    done(fx.approve(id, sent.payment.revision, fx.approver).await);
    assert!(facts().await.is_none());
}
