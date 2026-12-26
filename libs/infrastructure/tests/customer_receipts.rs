use chrono::{Duration, NaiveDate};
use domain::{
    entities::{
        currency::Currency,
        customer_invoice::{CustomerInvoiceKind, CustomerInvoiceStatus},
        customer_receipt::CustomerReceiptDetail,
        document_event::{DocumentAction, DocumentEventRecord},
        notification::{NotificationEntity, NotificationType},
        payable::PayableAmounts,
        receivable::StatementDocKind,
        vendor_payment::{PaymentMethod, PaymentStatus},
    },
    outbox::CreateNotificationJob,
    pagination::PageRequest,
    repositories::{
        customer_receipt::{
            CustomerReceiptFilter, CustomerReceiptPatch, CustomerReceiptRepo, NewCustomerReceipt,
            ReceiptAllocationRejection, ReceiptWrite,
        },
        notification::{NotificationDispatchRepo, NotificationFacts},
        receivable::{ReceivableInvoiceFilter, ReceivableRepo, StatementQuery},
        vendor_payment::NewAllocation,
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        sales::{customer_receipt::PgCustomerReceiptRepo, receivable::PgReceivableRepo},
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

fn done<T: std::fmt::Debug>(w: ReceiptWrite<T>) -> T {
    match w {
        ReceiptWrite::Done(v) => v,
        other => panic!("cần Done, nhận {other:?}"),
    }
}

fn rejected<T: std::fmt::Debug>(w: ReceiptWrite<T>) -> Vec<(i32, ReceiptAllocationRejection)> {
    match w {
        ReceiptWrite::AllocationsRejected(r) => r,
        other => panic!("cần AllocationsRejected, nhận {other:?}"),
    }
}

struct Doc<'a> {
    customer: Uuid,
    kind: &'a str,
    number: &'a str,
    total: &'a str,
    currency: Currency,
    date: NaiveDate,
    due: Option<NaiveDate>,
    status: &'a str,
    original: Option<Uuid>,
    series: Option<&'a str>,
}

struct Fx {
    pool: PgPool,
    repo: PgCustomerReceiptRepo,
    receivables: PgReceivableRepo,
    maker: Uuid,
    sender: Uuid,
    approver: Uuid,
    k1: Uuid,
    k2: Uuid,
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
        let mut customers = Vec::new();
        for code in ["K1", "K2"] {
            customers.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO customers (code, name, address, tax_code) \
                     VALUES ($1, 'Khách ' || $1, 'Q1', '0301') RETURNING id",
                )
                .bind(code)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        Self {
            repo: PgCustomerReceiptRepo::new(pool.clone()),
            receivables: PgReceivableRepo::new(pool.clone()),
            pool,
            maker: users[0],
            sender: users[1],
            approver: users[2],
            k1: customers[0],
            k2: customers[1],
        }
    }

    fn doc<'a>(&self, kind: &'a str, number: &'a str, total: &'a str) -> Doc<'a> {
        Doc {
            customer: self.k1,
            kind,
            number,
            total,
            currency: Currency::Vnd,
            date: day(11, 1),
            due: None,
            status: "POSTED",
            original: None,
            series: None,
        }
    }

    async fn insert(&self, d: Doc<'_>) -> Uuid {
        let prefix = match d.kind {
            "INVOICE" => "SI-",
            "CREDIT_NOTE" => "CN-",
            _ => "AO-",
        };
        let rate = if d.currency == Currency::Vnd {
            "1"
        } else {
            "25000"
        };
        let number = (d.kind != "OPENING").then_some(d.number);
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO customer_invoices (invoice_number, kind, customer_id, \
             original_invoice_id, series, number, invoice_date, due_date, currency, \
             exchange_rate, subtotal, status, created_by, posted_at, posted_by) \
             VALUES ($1 || $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::NUMERIC, $12::NUMERIC, \
                     'POSTED', $13, now(), $13) RETURNING id",
        )
        .bind(prefix)
        .bind(d.number)
        .bind(d.kind)
        .bind(d.customer)
        .bind(d.original)
        .bind(d.series)
        .bind(number)
        .bind(d.date)
        .bind(d.due)
        .bind(d.currency.as_str())
        .bind(rate)
        .bind(d.total)
        .bind(self.maker)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        match d.status {
            "DRAFT" => {
                sqlx::query(
                    "UPDATE customer_invoices SET status = 'DRAFT', posted_at = NULL, \
                     posted_by = NULL WHERE id = $1",
                )
                .bind(id)
                .execute(&self.pool)
                .await
                .unwrap();
            }
            "CANCELLED" => {
                sqlx::query(
                    "UPDATE customer_invoices SET status = 'CANCELLED', cancelled_at = now(), \
                     cancelled_by = created_by, cancel_reason = 'sai' WHERE id = $1",
                )
                .bind(id)
                .execute(&self.pool)
                .await
                .unwrap();
            }
            _ => {}
        }
        id
    }

    async fn invoice(&self, number: &str, total: &str) -> Uuid {
        self.insert(self.doc("INVOICE", number, total)).await
    }

    async fn credit_note(
        &self,
        original: Uuid,
        number: &str,
        total: &str,
        date: NaiveDate,
        applied: &str,
    ) -> Uuid {
        let id = self
            .insert(Doc {
                date,
                original: Some(original),
                ..self.doc("CREDIT_NOTE", number, total)
            })
            .await;
        if dec(applied) > Decimal::ZERO {
            sqlx::query(
                "INSERT INTO customer_settlements (credit_note_id, invoice_id, amount) \
                 VALUES ($1, $2, $3::NUMERIC)",
            )
            .bind(id)
            .bind(original)
            .bind(applied)
            .execute(&self.pool)
            .await
            .unwrap();
        }
        id
    }

    async fn outstanding(&self, invoice: Uuid) -> Decimal {
        sqlx::query_scalar(
            "SELECT inv.total_amount - COALESCE((SELECT sum(s.amount) \
             FROM customer_settlements s \
             LEFT JOIN customer_receipts r ON r.id = s.receipt_id \
             LEFT JOIN customer_invoices n ON n.id = s.credit_note_id \
             WHERE s.invoice_id = inv.id AND COALESCE(r.status, n.status) = 'POSTED'), 0) \
             FROM customer_invoices inv WHERE inv.id = $1",
        )
        .bind(invoice)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    fn receipt(&self, amount: &str, allocations: Vec<NewAllocation>) -> NewCustomerReceipt {
        NewCustomerReceipt {
            customer_id: self.k1,
            receipt_date: day(12, 5),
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

    async fn create(&self, receipt: NewCustomerReceipt) -> ReceiptWrite<CustomerReceiptDetail> {
        self.repo
            .create(receipt, &self.maker.to_string())
            .await
            .unwrap()
    }

    async fn submit(&self, id: Uuid, revision: i32) -> ReceiptWrite<CustomerReceiptDetail> {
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
    ) -> ReceiptWrite<CustomerReceiptDetail> {
        self.repo
            .approve(id, revision, user, &user.to_string())
            .await
            .unwrap()
    }

    async fn cancel(&self, id: Uuid) -> ReceiptWrite<CustomerReceiptDetail> {
        self.repo
            .cancel(
                id,
                self.approver,
                "thu nhầm".into(),
                &self.approver.to_string(),
            )
            .await
            .unwrap()
    }

    async fn pending(&self, receipt: NewCustomerReceipt) -> CustomerReceiptDetail {
        let d = done(self.create(receipt).await);
        done(self.submit(d.receipt.id, d.receipt.revision).await)
    }

    async fn posted(&self, receipt: NewCustomerReceipt) -> CustomerReceiptDetail {
        let d = self.pending(receipt).await;
        done(
            self.approve(d.receipt.id, d.receipt.revision, self.approver)
                .await,
        )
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
async fn receipt_goes_from_draft_to_posted_and_cancel_restores_the_debt(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let invoice = fx.invoice("A1", "1000").await;

    let draft = done(
        fx.create(fx.receipt("700", vec![pay(invoice, "600")]))
            .await,
    );
    let id = draft.receipt.id;
    assert!(draft.receipt.receipt_number.starts_with("RC"));
    assert_eq!(draft.receipt.status, PaymentStatus::Draft);
    assert_eq!(draft.receipt.customer.id, fx.k1);
    assert_eq!(draft.receipt.allocated_amount, dec("600"));
    assert_eq!(draft.receipt.unallocated_amount(), dec("100"));
    let allocation = &draft.allocations[0];
    assert_eq!(allocation.invoice.kind, CustomerInvoiceKind::Invoice);
    assert_eq!(allocation.invoice.number.as_deref(), Some("A1"));
    assert_eq!(allocation.invoice_outstanding, dec("1000"));
    assert_eq!(fx.outstanding(invoice).await, dec("1000"));

    assert_eq!(
        fx.submit(id, draft.receipt.revision + 1).await,
        ReceiptWrite::Stale
    );
    let sent = done(fx.submit(id, draft.receipt.revision).await);
    assert_eq!(sent.receipt.status, PaymentStatus::PendingApproval);
    assert_eq!(sent.receipt.submitted_by.as_ref().unwrap().id, fx.sender);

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
    assert_eq!(back.receipt.status, PaymentStatus::Draft);
    assert_eq!(back.receipt.reject_reason.as_deref(), Some("sai số tiền"));

    let edited = done(
        fx.repo
            .update(
                id,
                back.receipt.revision,
                CustomerReceiptPatch {
                    amount: Some(dec("600")),
                    reference_no: Some(Some("UNC-01".into())),
                    ..Default::default()
                },
                &fx.maker.to_string(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(edited.receipt.reference_no.as_deref(), Some("UNC-01"));
    assert_eq!(
        fx.submit(id, back.receipt.revision).await,
        ReceiptWrite::Stale
    );
    let sent = done(fx.submit(id, edited.receipt.revision).await);

    for user in [fx.maker, fx.sender] {
        assert_eq!(
            fx.approve(id, sent.receipt.revision, user).await,
            ReceiptWrite::SelfApproval
        );
    }
    assert_eq!(
        fx.approve(id, sent.receipt.revision - 1, fx.approver).await,
        ReceiptWrite::Stale
    );
    let posted = done(fx.approve(id, sent.receipt.revision, fx.approver).await);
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
    assert_eq!(posted.receipt.status, PaymentStatus::Posted);
    assert_eq!(posted.receipt.approved_by.as_ref().unwrap().id, fx.approver);
    assert_eq!(posted.allocations[0].invoice_outstanding, dec("400"));
    assert_eq!(fx.outstanding(invoice).await, dec("400"));
    assert_eq!(
        fx.repo.delete(id, "SYSTEM").await.unwrap(),
        ReceiptWrite::WrongStatus(PaymentStatus::Posted)
    );

    let cancelled = done(fx.cancel(id).await);
    assert_eq!(cancelled.receipt.status, PaymentStatus::Cancelled);
    assert_eq!(cancelled.receipt.cancel_reason.as_deref(), Some("thu nhầm"));
    assert_eq!(fx.outstanding(invoice).await, dec("1000"));
    assert_eq!(
        fx.cancel(id).await,
        ReceiptWrite::WrongStatus(PaymentStatus::Cancelled)
    );
    let listed = fx
        .repo
        .list(
            &CustomerReceiptFilter {
                status: Some(PaymentStatus::Cancelled),
                q: Some("khách k1".into()),
                ..Default::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(listed.total, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn allocations_must_match_customer_kind_currency_status_and_amount(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let mine = fx.invoice("A1", "1000").await;
    let other = fx
        .insert(Doc {
            customer: fx.k2,
            ..fx.doc("INVOICE", "B1", "1000")
        })
        .await;
    let usd = fx
        .insert(Doc {
            currency: Currency::Usd,
            ..fx.doc("INVOICE", "A2", "100")
        })
        .await;
    let missing = Uuid::now_v7();
    let draft = fx
        .insert(Doc {
            status: "DRAFT",
            ..fx.doc("INVOICE", "A3", "10")
        })
        .await;
    let gone = fx
        .insert(Doc {
            status: "CANCELLED",
            ..fx.doc("INVOICE", "A4", "10")
        })
        .await;
    let note = fx.credit_note(mine, "C1", "10", day(11, 2), "0").await;

    let r = rejected(
        fx.create(fx.receipt(
            "100",
            vec![
                pay(mine, "1"),
                pay(other, "1"),
                pay(usd, "1"),
                pay(missing, "1"),
                pay(draft, "1"),
                pay(gone, "1"),
                pay(note, "1"),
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
                ReceiptAllocationRejection::OtherCustomer {
                    invoice_number: "SI-B1".into()
                }
            ),
            (
                3,
                ReceiptAllocationRejection::CurrencyMismatch {
                    invoice_number: "SI-A2".into(),
                    currency: Currency::Usd
                }
            ),
            (4, ReceiptAllocationRejection::InvoiceNotFound),
            (
                5,
                ReceiptAllocationRejection::NotPosted {
                    invoice_number: "SI-A3".into(),
                    status: CustomerInvoiceStatus::Draft
                }
            ),
            (
                6,
                ReceiptAllocationRejection::NotPosted {
                    invoice_number: "SI-A4".into(),
                    status: CustomerInvoiceStatus::Cancelled
                }
            ),
            (
                7,
                ReceiptAllocationRejection::NotDebt {
                    invoice_number: "CN-C1".into(),
                    kind: CustomerInvoiceKind::CreditNote
                }
            ),
            (
                8,
                ReceiptAllocationRejection::Duplicate {
                    invoice_number: "SI-A1".into()
                }
            ),
        ]
    );
    assert_eq!(
        fx.create(fx.receipt("100", vec![pay(mine, "100.5")])).await,
        ReceiptWrite::AllocationsExceedAmount {
            requested: dec("100.5"),
            available: dec("100")
        }
    );
    assert_eq!(
        fx.create(NewCustomerReceipt {
            customer_id: Uuid::now_v7(),
            ..fx.receipt("100", vec![])
        })
        .await,
        ReceiptWrite::CustomerNotFound
    );

    let draft = done(fx.create(fx.receipt("100", vec![pay(mine, "60")])).await);
    let id = draft.receipt.id;
    let patch = |amount: Option<&str>, currency: Option<Currency>| CustomerReceiptPatch {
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
        update(draft.receipt.revision, patch(Some("59"), None)).await,
        ReceiptWrite::AmountBelowAllocated {
            allocated: dec("60")
        }
    );
    assert_eq!(
        update(draft.receipt.revision, patch(None, Some(Currency::Usd))).await,
        ReceiptWrite::CurrencyLocked
    );
    let cleared = done(
        fx.repo
            .replace_allocations(id, draft.receipt.revision, vec![], "SYSTEM")
            .await
            .unwrap(),
    );
    assert!(cleared.allocations.is_empty());
    assert_eq!(cleared.receipt.allocated_amount, Decimal::ZERO);
    assert_eq!(
        update(cleared.receipt.revision, patch(None, Some(Currency::Usd))).await,
        ReceiptWrite::ExchangeRateRequired
    );
    let usd_receipt = done(
        update(
            cleared.receipt.revision,
            CustomerReceiptPatch {
                currency: Some(Currency::Usd),
                exchange_rate: Some(dec("25100")),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(usd_receipt.receipt.amount_vnd, dec("2510000"));
    let usd_receipt = done(
        fx.repo
            .replace_allocations(
                id,
                usd_receipt.receipt.revision,
                vec![pay(usd, "100")],
                "SYSTEM",
            )
            .await
            .unwrap(),
    );
    assert_eq!(usd_receipt.receipt.unallocated_amount(), Decimal::ZERO);
    assert_eq!(
        fx.repo.delete(id, "SYSTEM").await.unwrap(),
        ReceiptWrite::Done(())
    );
    assert!(fx.repo.find(id).await.unwrap().is_none());
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM customer_settlements")
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn credit_notes_and_other_receipts_lower_what_can_be_collected(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let invoice = fx.invoice("A1", "1000").await;
    fx.credit_note(invoice, "C1", "300", day(11, 5), "300")
        .await;
    let waiting = fx
        .insert(Doc {
            status: "DRAFT",
            original: Some(invoice),
            ..fx.doc("CREDIT_NOTE", "C2", "100")
        })
        .await;
    sqlx::query(
        "INSERT INTO customer_settlements (credit_note_id, invoice_id, amount) \
         VALUES ($1, $2, 100)",
    )
    .bind(waiting)
    .bind(invoice)
    .execute(&fx.pool)
    .await
    .unwrap();
    assert_eq!(fx.outstanding(invoice).await, dec("700"));

    let over = rejected(
        fx.create(fx.receipt("800", vec![pay(invoice, "700.01")]))
            .await,
    );
    assert_eq!(
        over,
        [(
            1,
            ReceiptAllocationRejection::OverOutstanding {
                invoice_number: "SI-A1".into(),
                outstanding: dec("700"),
            }
        )]
    );
    fx.posted(fx.receipt("200", vec![pay(invoice, "200")]))
        .await;
    let last = done(
        fx.create(fx.receipt("500", vec![pay(invoice, "500")]))
            .await,
    );
    assert_eq!(last.allocations[0].invoice_outstanding, dec("500"));

    let opening = fx
        .insert(Doc {
            due: Some(day(11, 30)),
            ..fx.doc("OPENING", "O1", "250")
        })
        .await;
    let first = fx
        .pending(fx.receipt("250", vec![pay(opening, "250")]))
        .await;
    let second = fx
        .pending(fx.receipt("250", vec![pay(opening, "250")]))
        .await;
    assert_eq!(
        first.allocations[0].invoice.kind,
        CustomerInvoiceKind::Opening
    );
    assert_eq!(first.allocations[0].invoice.number, None);
    let (x, y) = tokio::join!(
        fx.approve(first.receipt.id, first.receipt.revision, fx.approver),
        fx.approve(second.receipt.id, second.receipt.revision, fx.approver)
    );
    let (won, lost) = match (&x, &y) {
        (ReceiptWrite::Done(_), _) => (x, y),
        _ => (y, x),
    };
    done(won);
    assert_eq!(rejected(lost).len(), 1);
    assert_eq!(fx.outstanding(opening).await, Decimal::ZERO);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn advance_is_allocated_later(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let advance = fx.posted(fx.receipt("1000", vec![])).await;
    let id = advance.receipt.id;
    assert_eq!(advance.receipt.unallocated_amount(), dec("1000"));
    let unallocated = async || {
        fx.repo
            .list(
                &CustomerReceiptFilter {
                    has_unallocated: Some(true),
                    customer_id: Some(fx.k1),
                    ..Default::default()
                },
                PAGE,
            )
            .await
            .unwrap()
            .total
    };
    assert_eq!(unallocated().await, 1);

    let invoice = fx.invoice("A1", "1200").await;
    let add = async |revision, amount: &str| {
        fx.repo
            .add_allocations(id, revision, vec![pay(invoice, amount)], "SYSTEM")
            .await
            .unwrap()
    };
    assert_eq!(
        add(advance.receipt.revision, "1000.01").await,
        ReceiptWrite::AllocationsExceedAmount {
            requested: dec("1000.01"),
            available: dec("1000")
        }
    );
    let part = done(add(advance.receipt.revision, "400").await);
    assert_eq!(
        add(advance.receipt.revision, "400").await,
        ReceiptWrite::Stale
    );
    let full = done(add(part.receipt.revision, "600").await);
    assert_eq!(full.allocations.len(), 1);
    assert_eq!(full.allocations[0].amount, dec("1000"));
    assert_eq!(full.receipt.unallocated_amount(), Decimal::ZERO);
    assert_eq!(unallocated().await, 0);
    assert_eq!(fx.outstanding(invoice).await, dec("200"));

    let draft = done(fx.create(fx.receipt("10", vec![])).await);
    assert_eq!(
        fx.repo
            .add_allocations(
                draft.receipt.id,
                draft.receipt.revision,
                vec![pay(invoice, "10")],
                "SYSTEM"
            )
            .await
            .unwrap(),
        ReceiptWrite::WrongStatus(PaymentStatus::Draft)
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn aging_buckets_advances_and_as_of_follow_dates(pool: PgPool) {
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
            fx.insert(Doc {
                date: day(1, 1),
                due: Some(as_of - Duration::days(late)),
                ..fx.doc("INVOICE", number, total)
            })
            .await,
        );
    }
    let opening = fx
        .insert(Doc {
            date: day(1, 1),
            ..fx.doc("OPENING", "NODUE", "5")
        })
        .await;
    fx.insert(Doc {
        currency: Currency::Usd,
        date: as_of,
        ..fx.doc("INVOICE", "USD", "7")
    })
    .await;
    let future = fx
        .insert(Doc {
            customer: fx.k2,
            date: as_of + Duration::days(1),
            ..fx.doc("INVOICE", "LATER", "50")
        })
        .await;
    fx.posted(fx.receipt("30", vec![pay(ids[7], "10")])).await;
    fx.credit_note(ids[5], "C1", "300", as_of, "100").await;

    let summary = async |date, q: Option<&str>, customer| {
        fx.receivables.summary(date, q, customer).await.unwrap()
    };
    let rows = summary(as_of, None, None).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].customer.id, fx.k1);
    assert_eq!(rows[0].currency, Currency::Vnd);
    assert_eq!(
        rows[0].amounts,
        PayableAmounts {
            outstanding: dec("13226"),
            not_due: dec("1"),
            overdue_1_30: dec("30"),
            overdue_31_60: dec("300"),
            overdue_61_90: dec("2900"),
            overdue_over_90: dec("9990"),
            no_due_date: dec("5"),
            advance: dec("220"),
        }
    );
    assert_eq!(rows[0].amounts.net(), dec("13006"));
    assert_eq!(rows[1].currency, Currency::Usd);
    assert_eq!(rows[1].amounts.outstanding, dec("7"));

    let before = summary(as_of - Duration::days(1), None, None).await;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].amounts.outstanding, dec("13336"));
    assert_eq!(before[0].amounts.advance, Decimal::ZERO);
    assert_eq!(before[0].amounts.not_due, dec("11"));
    let after = summary(as_of + Duration::days(1), None, Some(fx.k2)).await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].amounts.outstanding, dec("50"));
    assert_eq!(
        summary(as_of + Duration::days(1), Some("khách k2"), None)
            .await
            .len(),
        1
    );
    assert!(summary(as_of, Some("%"), None).await.is_empty());

    let filter = ReceivableInvoiceFilter {
        as_of,
        q: None,
        customer_id: Some(fx.k1),
        kind: None,
        currency: Some(Currency::Vnd),
        overdue: Some(true),
        due_to: None,
        sort: vec![],
    };
    let overdue = fx.receivables.invoices(&filter, PAGE).await.unwrap();
    assert_eq!(overdue.total, 7);
    let oldest = overdue.items.iter().find(|i| i.id == ids[7]).unwrap();
    assert_eq!(oldest.outstanding_amount, dec("9990"));
    assert_eq!(oldest.paid_amount, dec("10"));
    assert_eq!(oldest.days_overdue, Some(91));
    let reduced = overdue.items.iter().find(|i| i.id == ids[5]).unwrap();
    assert_eq!(reduced.outstanding_amount, dec("900"));
    let open = fx
        .receivables
        .invoices(
            &ReceivableInvoiceFilter {
                customer_id: None,
                currency: None,
                overdue: Some(false),
                ..filter.clone()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(open.total, 3);
    assert!(open.items.iter().all(|i| i.id != future));
    let openings = fx
        .receivables
        .invoices(
            &ReceivableInvoiceFilter {
                kind: Some(CustomerInvoiceKind::Opening),
                overdue: None,
                ..filter
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(openings.total, 1);
    assert_eq!(openings.items[0].id, opening);
    assert_eq!(openings.items[0].number, None);
    assert_eq!(openings.items[0].days_overdue, None);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn credit_note_surplus_counts_as_advance(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let invoice = fx.invoice("A1", "100").await;
    fx.credit_note(invoice, "C1", "250", day(11, 10), "100")
        .await;
    let rows = fx
        .receivables
        .summary(day(11, 30), None, None)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].amounts.outstanding, Decimal::ZERO);
    assert_eq!(rows[0].amounts.advance, dec("150"));
    assert_eq!(rows[0].amounts.net(), dec("-150"));
    let earlier = fx
        .receivables
        .summary(day(11, 9), None, None)
        .await
        .unwrap();
    assert_eq!(earlier[0].amounts.outstanding, dec("100"));
    assert_eq!(earlier[0].amounts.advance, Decimal::ZERO);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn notice_for_receipt_pending_approval(pool: PgPool) {
    let fx = Fx::new(pool.clone()).await;
    let notices = PgNotificationRepo::new(pool.clone());
    let invoice = fx.invoice("A1", "100").await;
    let sent = fx.pending(fx.receipt("80", vec![pay(invoice, "50")])).await;
    let id = sent.receipt.id;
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
    assert_eq!(queued.len(), 1);
    assert_eq!(
        queued[0].kind,
        NotificationType::CustomerReceiptPendingApproval
    );
    assert_eq!(queued[0].entity_type, NotificationEntity::CustomerReceipt);
    assert_eq!(queued[0].entity_id, id);
    assert_eq!(queued[0].actor_id, Some(fx.sender));

    let facts = async || {
        notices
            .facts(
                NotificationType::CustomerReceiptPendingApproval,
                NotificationEntity::CustomerReceipt,
                id,
            )
            .await
            .unwrap()
    };
    let Some(NotificationFacts::CustomerReceiptPendingApproval(f)) = facts().await else {
        panic!("phải có dữ kiện phiếu thu");
    };
    assert_eq!(f.receipt_number, sent.receipt.receipt_number);
    assert_eq!(f.customer_code, "K1");
    assert_eq!((f.amount, f.allocated_amount), (dec("80"), dec("50")));
    assert_eq!(f.invoice_count, 1);
    assert_eq!(f.submitted_by.as_deref(), Some("gui"));
    done(fx.approve(id, sent.receipt.revision, fx.approver).await);
    assert!(facts().await.is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn statement_runs_from_the_opening_balance(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.insert(Doc {
        date: day(10, 15),
        ..fx.doc("OPENING", "O1", "500")
    })
    .await;
    let invoice = fx
        .insert(Doc {
            date: day(11, 3),
            series: Some("1C26TAA"),
            ..fx.doc("INVOICE", "B1", "1000")
        })
        .await;
    fx.insert(Doc {
        date: day(11, 10),
        currency: Currency::Usd,
        ..fx.doc("INVOICE", "U1", "50")
    })
    .await;
    fx.insert(Doc {
        date: day(11, 5),
        status: "DRAFT",
        ..fx.doc("INVOICE", "B2", "999")
    })
    .await;
    fx.insert(Doc {
        date: day(12, 2),
        ..fx.doc("INVOICE", "B3", "777")
    })
    .await;
    fx.insert(Doc {
        customer: fx.k2,
        date: day(11, 3),
        ..fx.doc("INVOICE", "X1", "888")
    })
    .await;
    fx.credit_note(invoice, "C1", "200", day(11, 25), "200")
        .await;
    let receipt = |date, amount, method, reference: Option<&str>| NewCustomerReceipt {
        receipt_date: date,
        method,
        reference_no: reference.map(str::to_owned),
        ..fx.receipt(amount, vec![])
    };
    fx.posted(receipt(day(10, 20), "100", PaymentMethod::Cash, None))
        .await;
    let early = fx
        .posted(receipt(
            day(11, 3),
            "50",
            PaymentMethod::BankTransfer,
            Some("UNC-1"),
        ))
        .await;
    fx.posted(receipt(day(11, 20), "300", PaymentMethod::Cash, None))
        .await;
    let dropped = fx
        .posted(receipt(day(11, 21), "40", PaymentMethod::Cash, None))
        .await;
    done(fx.cancel(dropped.receipt.id).await);
    fx.pending(receipt(day(11, 22), "60", PaymentMethod::Cash, None))
        .await;

    let query = StatementQuery {
        customer_id: fx.k1,
        from: day(11, 1),
        to: day(11, 30),
        currency: None,
    };
    let s = fx.receivables.statement(query).await.unwrap().unwrap();
    assert_eq!(s.customer.code, "K1");
    assert_eq!(s.customer.address.as_deref(), Some("Q1"));
    assert_eq!(s.currency, Currency::Vnd);
    assert_eq!(s.currencies, [Currency::Vnd, Currency::Usd]);
    assert_eq!(s.opening_balance, dec("400"));
    let kinds: Vec<_> = s.entries.iter().map(|e| e.doc_kind).collect();
    assert_eq!(
        kinds,
        [
            StatementDocKind::Invoice,
            StatementDocKind::Receipt,
            StatementDocKind::Receipt,
            StatementDocKind::CreditNote
        ]
    );
    let balances: Vec<_> = s.entries.iter().map(|e| e.balance).collect();
    assert_eq!(
        balances,
        [dec("1400"), dec("1350"), dec("1050"), dec("850")]
    );
    assert_eq!(s.entries[0].doc_id, invoice);
    assert_eq!(s.entries[0].doc_number, "SI-B1");
    assert_eq!(s.entries[0].reference.as_deref(), Some("1C26TAA B1"));
    assert_eq!(s.entries[0].debit, dec("1000"));
    assert_eq!(s.entries[1].doc_id, early.receipt.id);
    assert_eq!(s.entries[1].reference.as_deref(), Some("UNC-1"));
    assert_eq!(s.entries[1].description, "Thu tiền (chuyển khoản)");
    assert_eq!(s.entries[2].description, "Thu tiền (tiền mặt)");
    assert_eq!(s.entries[3].description, "Điều chỉnh giảm cho SI-B1");
    assert_eq!(s.entries[3].credit, dec("200"));
    assert_eq!((s.total_debit, s.total_credit), (dec("1000"), dec("550")));
    assert_eq!(s.closing_balance, dec("850"));

    let usd = fx
        .receivables
        .statement(StatementQuery {
            currency: Some(Currency::Usd),
            ..query
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(usd.currency, Currency::Usd);
    assert_eq!(usd.opening_balance, Decimal::ZERO);
    assert_eq!(usd.entries.len(), 1);
    assert_eq!(usd.closing_balance, dec("50"));

    let later = fx
        .receivables
        .statement(StatementQuery {
            from: day(12, 1),
            to: day(12, 31),
            ..query
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(later.opening_balance, dec("850"));
    assert_eq!(later.entries[0].description, "Hoá đơn bán");
    assert_eq!(later.closing_balance, dec("1627"));

    let empty = fx
        .receivables
        .statement(StatementQuery {
            customer_id: fx.k2,
            currency: Some(Currency::Usd),
            ..query
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(empty.currencies, [Currency::Vnd]);
    assert!(empty.entries.is_empty());
    assert_eq!(empty.closing_balance, Decimal::ZERO);
    assert!(
        fx.receivables
            .statement(StatementQuery {
                customer_id: Uuid::now_v7(),
                ..query
            })
            .await
            .unwrap()
            .is_none()
    );
}
