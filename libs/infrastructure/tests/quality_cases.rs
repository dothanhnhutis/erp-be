use chrono::NaiveDate;
use domain::{
    entities::{
        document_event::DocumentAction,
        notification::{NotificationEntity, NotificationType},
        operation_mode::OperationMode,
        quality::{
            DocStatus, QualityDoc, ReleaseCheckKind, ReleaseCheckState,
            case::{QualityCase, Severity},
            complaint::{ComplaintContent, ComplaintFilter, ComplaintText, Complaints},
            deviation::{
                DeviationArea, DeviationContent, DeviationFilter, DeviationText, Deviations,
                Disposition,
            },
            document::{
                ControlledDocumentContent, ControlledDocumentFilter, ControlledDocuments,
                DocumentCategory,
            },
            internal_audit::{Finding, InternalAudit, InternalAudits},
            training::{Attendee, TrainingContent, TrainingFilter, TrainingText, Trainings},
        },
        stock::LotStatus,
    },
    pagination::PageRequest,
    repositories::{
        notification::{NotificationDispatchRepo, NotificationFacts},
        operation_mode::OperationModeRepo,
        quality::{
            QualityRefusal, case::CaseRepo, file::QualityFileRepo, test_report::TestReportRepo,
        },
        stock::NewCoaFile,
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        operation_mode::PgOperationModeRepo,
        quality::{
            case::{PgCase, PgCaseRepo},
            file::PgQualityFileRepo,
            test_report::PgTestReportRepo,
        },
    },
    seed::system::sync_system,
};
use sqlx::PgPool;
use uuid::Uuid;

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 20,
};

struct Fx {
    pool: PgPool,
    author: Uuid,
    chief: Uuid,
    item: Uuid,
    lot: Uuid,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let mut users = Vec::new();
        for name in ["author", "chief"] {
            users.push(
                sqlx::query_scalar(
                    "INSERT INTO users (email, username, status, password_hash) \
                     VALUES ($1 || '@test.vn', $1, 'ACTIVE', 'x') RETURNING id",
                )
                .bind(name)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let item: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc, \
             is_stock_tracked) SELECT 'KEM', 'Kem dưỡng', 'SEMI_FINISHED', id, TRUE, TRUE, TRUE \
             FROM uoms WHERE code = 'KG' RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let lot = sqlx::query_scalar(
            "INSERT INTO lots (lot_code, item_id, status, unit_cost_vnd, received_at) \
             VALUES ('TP01', $1, 'QUARANTINE', 1000, now()) RETURNING id",
        )
        .bind(item)
        .fetch_one(&pool)
        .await
        .unwrap();
        Self {
            pool,
            author: users[0],
            chief: users[1],
            item,
            lot,
        }
    }

    fn cases<C: PgCase>(&self) -> PgCaseRepo<C> {
        PgCaseRepo::new(self.pool.clone())
    }

    async fn state(&self) -> ReleaseCheckState {
        PgTestReportRepo::new(self.pool.clone())
            .release_check(self.lot)
            .await
            .unwrap()
            .unwrap()
            .items
            .into_iter()
            .find(|i| i.kind == ReleaseCheckKind::Deviation)
            .unwrap()
            .state
    }

    async fn close<C: PgCase>(&self, id: Uuid) -> i32 {
        let repo = self.cases::<C>();
        let sent = repo.submit(id, self.author).await.unwrap().unwrap();
        repo.approve(id, sent.case.header.revision, self.chief)
            .await
            .unwrap()
            .unwrap()
            .case
            .header
            .revision
    }
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

fn deviation(lot_ids: Vec<Uuid>) -> DeviationContent {
    DeviationContent {
        text: DeviationText {
            area: DeviationArea::Storage,
            severity: Severity::Major,
            title: "Kho quá nóng".into(),
            occurred_on: day(20),
            description: "Kho lên 35 độ trong 6 giờ".into(),
            containment: None,
            impact: None,
            root_cause: None,
            corrective_action: None,
            preventive_action: None,
            disposition: None,
        },
        order_id: None,
        lot_ids,
    }
}

fn concluded(lot_ids: Vec<Uuid>, disposition: Disposition) -> DeviationContent {
    let mut c = deviation(lot_ids);
    c.text.impact = Some("Có thể tách lớp".into());
    c.text.root_cause = Some("Hỏng máy lạnh".into());
    c.text.corrective_action = Some("Sửa máy lạnh".into());
    c.text.disposition = Some(disposition);
    c
}

fn complaint(fx: &Fx, customer_id: Uuid) -> ComplaintContent {
    ComplaintContent {
        text: ComplaintText {
            severity: Severity::Critical,
            title: "Khách bị kích ứng".into(),
            received_on: day(21),
            contact: None,
            qty_text: Some("2 hộp".into()),
            description: "Đỏ da sau khi dùng".into(),
            investigation: None,
            justified: None,
            root_cause: None,
            corrective_action: None,
            recall_needed: None,
            reply: None,
            replied_on: None,
        },
        customer_id: Some(customer_id),
        item_id: None,
        lot_id: Some(fx.lot),
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn an_open_deviation_holds_the_lot_until_it_is_closed(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = fx.cases::<Deviations>();
    assert_eq!(fx.state().await, ReleaseCheckState::NotNeeded);
    assert_eq!(
        repo.create(deviation(vec![Uuid::nil()]), fx.author)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::LotNotFound
    );
    let mut wrong_order = deviation(vec![]);
    wrong_order.order_id = Some(Uuid::nil());
    assert_eq!(
        repo.create(wrong_order, fx.author)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::OrderNotFound
    );

    let d = repo
        .create(deviation(vec![fx.lot]), fx.author)
        .await
        .unwrap()
        .unwrap()
        .case;
    let id = d.header.id;
    assert!(d.header.doc_number.starts_with("SL"));
    assert_eq!(d.body.lots[0].lot_code, "TP01");
    assert_eq!(fx.state().await, ReleaseCheckState::Missing);
    let Err(QualityRefusal::Incomplete(missing)) = repo.submit(id, fx.author).await.unwrap() else {
        panic!("gửi duyệt được khi chưa kết luận");
    };
    assert_eq!(missing.len(), 4);
    assert_eq!(
        repo.update(id, 9, deviation(vec![]), fx.author)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::Stale
    );
    let without_lot = repo
        .update(id, 1, deviation(vec![]), fx.author)
        .await
        .unwrap()
        .unwrap()
        .case;
    assert!(without_lot.body.lots.is_empty());
    assert_eq!(fx.state().await, ReleaseCheckState::NotNeeded);
    let d = repo
        .update(
            id,
            without_lot.header.revision,
            concluded(vec![fx.lot], Disposition::Accept),
            fx.author,
        )
        .await
        .unwrap()
        .unwrap()
        .case;

    let sent = repo.submit(id, fx.author).await.unwrap().unwrap().case;
    assert_eq!(sent.header.status, DocStatus::Submitted);
    let facts = PgNotificationRepo::new(fx.pool.clone())
        .facts(
            NotificationType::QualityPendingReview,
            NotificationEntity::Deviation,
            id,
        )
        .await
        .unwrap();
    assert!(matches!(
        facts,
        Some(NotificationFacts::QualityPendingReview { name, .. })
            if name == format!("Phiếu sai lệch {}", d.header.doc_number)
    ));
    assert!(
        sqlx::query("DELETE FROM deviation_lots WHERE deviation_id = $1")
            .bind(id)
            .execute(&fx.pool)
            .await
            .is_err()
    );
    assert_eq!(
        repo.cancel(id, "Nhầm".into(), fx.chief)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::WrongStatus("SUBMITTED")
    );
    let seen = sent.header.revision;
    assert_eq!(
        repo.approve(id, seen, fx.author)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::SelfApproval
    );
    let back = repo
        .reject(id, "Làm rõ nguyên nhân".into(), fx.chief)
        .await
        .unwrap()
        .unwrap()
        .case;
    assert_eq!(
        back.header.review_notes.as_deref(),
        Some("Làm rõ nguyên nhân")
    );
    assert_eq!(fx.state().await, ReleaseCheckState::Missing);
    repo.submit(id, fx.author).await.unwrap().unwrap();
    assert_eq!(
        repo.approve(id, seen, fx.chief).await.unwrap().unwrap_err(),
        QualityRefusal::Stale
    );
    let closed = repo
        .approve(id, back.header.revision, fx.chief)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.case.header.status, DocStatus::Approved);
    assert_eq!(closed.events.len(), 4);
    assert_eq!(fx.state().await, ReleaseCheckState::Ok);

    let hit = |f| {
        let repo = fx.cases::<Deviations>();
        async move { repo.list(&f, PAGE).await.unwrap().total }
    };
    let by_lot = DeviationFilter {
        q: Some("kho quá".into()),
        status: Some(DocStatus::Approved),
        severity: Some(Severity::Major),
        lot_id: Some(fx.lot),
        order_id: None,
    };
    assert_eq!(hit(by_lot.clone()).await, 1);
    assert_eq!(
        hit(DeviationFilter {
            severity: Some(Severity::Minor),
            ..by_lot
        })
        .await,
        0
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn closing_with_rejection_rejects_the_lots(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = fx.cases::<Deviations>();
    let cancelled = repo
        .create(deviation(vec![fx.lot]), fx.author)
        .await
        .unwrap()
        .unwrap()
        .case
        .header
        .id;
    let gone = repo
        .cancel(cancelled, "Ghi trùng".into(), fx.chief)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(gone.case.header.cancel_reason.as_deref(), Some("Ghi trùng"));
    assert!(
        gone.events
            .iter()
            .any(|e| e.action == DocumentAction::Cancel)
    );
    assert_eq!(fx.state().await, ReleaseCheckState::NotNeeded);

    let id = repo
        .create(concluded(vec![fx.lot], Disposition::Reject), fx.author)
        .await
        .unwrap()
        .unwrap()
        .case
        .header
        .id;
    fx.close::<Deviations>(id).await;
    let d = repo.find(id).await.unwrap().unwrap().case;
    assert_eq!(d.body.lots[0].status, LotStatus::Rejected);
    assert_eq!(fx.state().await, ReleaseCheckState::Failed);
    let notes: Option<String> = sqlx::query_scalar(
        "SELECT notes FROM lot_status_events WHERE lot_id = $1 AND to_status = 'REJECTED'",
    )
    .bind(fx.lot)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert!(notes.unwrap().contains(&d.header.doc_number));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn complaints_close_only_after_the_customer_is_answered(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = fx.cases::<Complaints>();
    let customer: Uuid = sqlx::query_scalar(
        "INSERT INTO customers (code, name) VALUES ('KH01', 'Khách 01') RETURNING id",
    )
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        repo.create(complaint(&fx, Uuid::nil()), fx.author)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::CustomerNotFound
    );
    let mut wrong_item = complaint(&fx, customer);
    wrong_item.item_id = Some(Uuid::nil());
    assert_eq!(
        repo.create(wrong_item, fx.author)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::ItemNotFound
    );
    let c = repo
        .create(complaint(&fx, customer), fx.author)
        .await
        .unwrap()
        .unwrap()
        .case;
    let id = c.header.id;
    assert!(c.header.doc_number.starts_with("KN"));
    assert_eq!(c.body.item.as_ref().unwrap().id, fx.item);
    assert_eq!(Complaints::missing(&c.body).len(), 6);
    assert!(matches!(
        repo.submit(id, fx.author).await.unwrap(),
        Err(QualityRefusal::Incomplete(_))
    ));
    let mut answered = complaint(&fx, customer);
    answered.text.investigation = Some("Mẫu lưu đạt".into());
    answered.text.justified = Some(false);
    answered.text.corrective_action = Some("Tư vấn cách dùng".into());
    answered.text.recall_needed = Some(false);
    answered.text.reply = Some("Đã gọi giải thích".into());
    answered.text.replied_on = Some(day(22));
    repo.update(id, 1, answered, fx.author)
        .await
        .unwrap()
        .unwrap();
    fx.close::<Complaints>(id).await;
    let filter = |lot_id| ComplaintFilter {
        customer_id: Some(customer),
        lot_id,
        ..ComplaintFilter::default()
    };
    let found = repo.list(&filter(Some(fx.lot)), PAGE).await.unwrap();
    assert_eq!(found.total, 1);
    assert_eq!(found.items[0].header.status, DocStatus::Approved);
    assert_eq!(
        repo.list(&filter(Some(Uuid::nil())), PAGE)
            .await
            .unwrap()
            .total,
        0
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn deviations_do_not_hold_lots_in_basic_mode(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.cases::<Deviations>()
        .create(deviation(vec![fx.lot]), fx.author)
        .await
        .unwrap()
        .unwrap();
    let blocking = || async {
        PgTestReportRepo::new(fx.pool.clone())
            .release_check(fx.lot)
            .await
            .unwrap()
            .unwrap()
            .blocking()
            .len()
    };
    let gmp = blocking().await;
    assert!(gmp > 0);
    PgOperationModeRepo::new(fx.pool.clone())
        .change(OperationMode::Basic, "Về Cơ bản".into(), fx.chief)
        .await
        .unwrap();
    assert_eq!(blocking().await, 0);
}

fn document(code: &str) -> ControlledDocumentContent {
    ControlledDocumentContent {
        code: code.into(),
        category: DocumentCategory::Sop,
        title: "Vệ sinh phòng pha chế".into(),
        owner: None,
        change_summary: Some("Ban hành lần đầu".into()),
        effective_on: Some(day(28)),
        review_on: None,
        training_required: true,
    }
}

async fn attach(fx: &Fx, id: Uuid) -> Result<usize, QualityRefusal> {
    let file_id = Uuid::now_v7();
    PgQualityFileRepo::new(fx.pool.clone())
        .attach(
            QualityDoc::ControlledDocument,
            id,
            NewCoaFile {
                file_id,
                destination: "quality/thu".into(),
                file_name: format!("{file_id}.pdf"),
                original_name: "sop.pdf".into(),
                mime_type: "application/pdf",
                size: 10,
            },
            None,
            fx.author,
        )
        .await
        .unwrap()
        .map(|files| files.len())
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn a_new_document_version_replaces_the_old_one(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = fx.cases::<ControlledDocuments>();
    let create = |code| repo.create(document(code), fx.author);
    let first = create("SOP-01").await.unwrap().unwrap().case;
    let id = first.header.id;
    assert_eq!(first.body.version, 1);
    assert_eq!(
        create("SOP-01").await.unwrap().unwrap_err(),
        QualityRefusal::VersionOpen(first.header.doc_number)
    );
    let Err(QualityRefusal::Incomplete(missing)) = repo.submit(id, fx.author).await.unwrap() else {
        panic!("gửi duyệt được khi chưa có file");
    };
    assert_eq!(missing.len(), 1);
    assert_eq!(attach(&fx, id).await, Ok(1));
    fx.close::<ControlledDocuments>(id).await;
    assert_eq!(
        attach(&fx, id).await,
        Err(QualityRefusal::WrongStatus("APPROVED"))
    );

    let second = create("SOP-01").await.unwrap().unwrap().case;
    assert_eq!(second.body.version, 2);
    let current = |current| ControlledDocumentFilter {
        current: Some(current),
        ..ControlledDocumentFilter::default()
    };
    let now = repo.list(&current(true), PAGE).await.unwrap();
    assert_eq!(now.items[0].header.id, id);
    attach(&fx, second.header.id).await.unwrap();
    fx.close::<ControlledDocuments>(second.header.id).await;
    let now = repo.list(&current(true), PAGE).await.unwrap();
    assert_eq!(now.total, 1);
    assert_eq!(now.items[0].header.id, second.header.id);
    let old = repo.find(id).await.unwrap().unwrap().case;
    assert!(old.body.superseded_at.is_some());

    let other = create("SOP-02").await.unwrap().unwrap().case;
    let moved = repo
        .update(
            other.header.id,
            other.header.revision,
            document("SOP-01"),
            fx.author,
        )
        .await
        .unwrap()
        .unwrap()
        .case;
    assert_eq!(moved.body.version, 3);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn trainings_need_a_result_for_every_attendee(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let documents = fx.cases::<ControlledDocuments>();
    let doc = documents
        .create(document("SOP-01"), fx.author)
        .await
        .unwrap()
        .unwrap()
        .case
        .header
        .id;
    let training = |document_id, passed| TrainingContent {
        text: TrainingText {
            title: "Vệ sinh tay".into(),
            held_on: day(20),
            trainer: Some("Chị Lan".into()),
            content: Some("Các bước rửa tay".into()),
            assessment: None,
            attendees: vec![Attendee {
                name: "Nguyễn An".into(),
                department: Some("Pha chế".into()),
                passed,
                notes: None,
            }],
        },
        document_id: Some(document_id),
    };
    let repo = fx.cases::<Trainings>();
    assert_eq!(
        repo.create(training(Uuid::nil(), None), fx.author)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::DocumentNotFound
    );
    let t = repo
        .create(training(doc, None), fx.author)
        .await
        .unwrap()
        .unwrap()
        .case;
    let id = t.header.id;
    assert_eq!(t.body.document.as_ref().unwrap().code, "SOP-01");
    assert_eq!(Trainings::missing(&t.body), ["kết quả của từng người dự"]);
    repo.update(id, 1, training(doc, Some(true)), fx.author)
        .await
        .unwrap()
        .unwrap();
    fx.close::<Trainings>(id).await;
    let found = repo
        .list(
            &TrainingFilter {
                q: Some("nguyễn an".into()),
                document_id: Some(doc),
                ..TrainingFilter::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(found.total, 1);
    let d = documents.find(doc).await.unwrap().unwrap().case;
    assert_eq!(d.body.training_count, 1);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn internal_audits_close_when_every_finding_is_fixed(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let repo = fx.cases::<InternalAudits>();
    let audit = |done_on| InternalAudit {
        title: "Quý 4".into(),
        scope: "Kho và phòng pha chế".into(),
        planned_on: day(20),
        held_on: Some(day(21)),
        auditors: Some("Ban chất lượng".into()),
        findings: vec![Finding {
            description: "Thiếu nhãn vệ sinh".into(),
            severity: Severity::Minor,
            action: Some("In nhãn".into()),
            responsible: Some("Tổ pha chế".into()),
            due_on: Some(day(25)),
            done_on,
        }],
        conclusion: Some("Đạt".into()),
    };
    let id = repo
        .create(audit(None), fx.author)
        .await
        .unwrap()
        .unwrap()
        .case
        .header
        .id;
    assert!(matches!(
        repo.submit(id, fx.author).await.unwrap(),
        Err(QualityRefusal::Incomplete(_))
    ));
    repo.update(id, 1, audit(Some(day(24))), fx.author)
        .await
        .unwrap()
        .unwrap();
    fx.close::<InternalAudits>(id).await;
}
