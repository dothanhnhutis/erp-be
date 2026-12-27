use chrono::NaiveDate;
use domain::{
    entities::{
        document_event::DocumentAction,
        notification::{NotificationEntity, NotificationType},
        operation_mode::OperationMode,
        quality::{
            QualityDoc, ReleaseCheckKind, ReleaseCheckState,
            spec::{Criterion, CriterionKind, SpecDetail, SpecStatus},
            test_report::{TestReportDetail, TestReportStatus},
        },
        stock::{LotDetail, LotStatus, QcAction, ReevaluationResult},
    },
    pagination::PageRequest,
    repositories::{
        notification::{NotificationDispatchRepo, NotificationFacts},
        operation_mode::OperationModeRepo,
        quality::{
            QualityRefusal,
            file::QualityFileRepo,
            spec::{SpecContent, SpecFilter, SpecRepo},
            test_report::{TestReportContent, TestReportFilter, TestReportRepo, TestResultInput},
        },
        stock::{LotQcWrite, LotRepo, NewCoaFile},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        operation_mode::PgOperationModeRepo,
        quality::{file::PgQualityFileRepo, spec::PgSpecRepo, test_report::PgTestReportRepo},
        stock::lot::PgLotRepo,
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

const PAGE: PageRequest = PageRequest {
    page: 1,
    page_size: 20,
};

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn numeric(name: &str, min: Option<&str>, max: Option<&str>) -> Criterion {
    Criterion {
        name: name.into(),
        method: Some("Dược điển".into()),
        kind: CriterionKind::Numeric,
        min_value: min.map(dec),
        max_value: max.map(dec),
        unit: Some("%".into()),
        expected: None,
    }
}

fn qualitative(name: &str) -> Criterion {
    Criterion {
        name: name.into(),
        method: None,
        kind: CriterionKind::Qualitative,
        min_value: None,
        max_value: None,
        unit: None,
        expected: Some("Không màu, trong".into()),
    }
}

fn content(criteria: Vec<Criterion>) -> SpecContent {
    SpecContent {
        sampling: Some("√n + 1 thùng".into()),
        notes: None,
        criteria,
    }
}

struct Fx {
    pool: PgPool,
    specs: PgSpecRepo,
    reports: PgTestReportRepo,
    files: PgQualityFileRepo,
    lots: PgLotRepo,
    modes: PgOperationModeRepo,
    tester: Uuid,
    chief: Uuid,
    item: Uuid,
    today: NaiveDate,
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let mut users = Vec::new();
        for name in ["tester", "chief"] {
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
        let item = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc, \
             is_stock_tracked) SELECT 'NIA', 'Niacinamide', 'RAW_MATERIAL', id, TRUE, TRUE, TRUE \
             FROM uoms WHERE code = 'KG' RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let today = sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
            .fetch_one(&pool)
            .await
            .unwrap();
        Self {
            specs: PgSpecRepo::new(pool.clone()),
            reports: PgTestReportRepo::new(pool.clone()),
            files: PgQualityFileRepo::new(pool.clone()),
            lots: PgLotRepo::new(pool.clone()),
            modes: PgOperationModeRepo::new(pool.clone()),
            pool,
            tester: users[0],
            chief: users[1],
            item,
            today,
        }
    }

    async fn lot(&self, code: &str) -> Uuid {
        sqlx::query_scalar(
            "WITH f AS (INSERT INTO files (original_name, mime_type, destination, file_name, \
                        path, size, uploaded_by, visibility) \
                        VALUES ('coa.pdf', 'application/pdf', 'coa', $2 || '.pdf', \
                                'coa/' || $2 || '.pdf', 1, $3, 'PRIVATE') RETURNING id), \
             v AS (INSERT INTO vendor_lots (item_id, vendor_lot_code, coa_file_id) \
                   SELECT $1, $2, id FROM f RETURNING id) \
             INSERT INTO lots (lot_code, item_id, vendor_lot_id, status, unit_cost_vnd, received_at) \
             SELECT $2, $1, id, 'QUARANTINE', 1000, now() FROM v RETURNING id",
        )
        .bind(self.item)
        .bind(code)
        .bind(self.tester)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn draft_spec(&self, criteria: Vec<Criterion>) -> SpecDetail {
        self.specs
            .create(self.item, content(criteria), self.tester)
            .await
            .unwrap()
            .unwrap()
    }

    async fn approve_spec(&self, id: Uuid) -> SpecDetail {
        let d = self.specs.submit(id, self.tester).await.unwrap().unwrap();
        self.specs
            .approve(id, d.spec.revision, self.chief)
            .await
            .unwrap()
            .unwrap()
    }

    async fn standard_spec(&self) -> SpecDetail {
        let d = self
            .draft_spec(vec![
                numeric("Hàm lượng", Some("99"), Some("101")),
                qualitative("Cảm quan"),
            ])
            .await;
        self.approve_spec(d.spec.id).await
    }

    fn results(&self, assay: &str, look: bool) -> TestReportContent {
        TestReportContent {
            sampled_on: Some(self.today),
            sampled_by: Some("An".into()),
            tested_on: Some(self.today),
            results: vec![
                TestResultInput {
                    line_no: 1,
                    value: Some(dec(assay)),
                    observed: None,
                    passed: None,
                },
                TestResultInput {
                    line_no: 2,
                    value: None,
                    observed: (!look).then(|| "Ngả vàng".into()),
                    passed: Some(look),
                },
            ],
            ..TestReportContent::default()
        }
    }

    async fn report(&self, lot: Uuid, assay: &str, look: bool) -> TestReportDetail {
        let d = self
            .reports
            .create(lot, self.tester)
            .await
            .unwrap()
            .unwrap();
        let d = self
            .reports
            .update(
                d.report.id,
                d.report.revision,
                self.results(assay, look),
                self.tester,
            )
            .await
            .unwrap()
            .unwrap();
        let d = self
            .reports
            .submit(d.report.id, self.tester)
            .await
            .unwrap()
            .unwrap();
        self.reports
            .approve(d.report.id, d.report.revision, self.chief)
            .await
            .unwrap()
            .unwrap()
    }

    async fn qc(&self, lot: Uuid, action: QcAction) -> LotQcWrite<LotDetail> {
        self.lots
            .change_status(
                lot,
                action,
                self.chief,
                Some("QC".into()),
                None,
                &self.chief.to_string(),
            )
            .await
            .unwrap()
    }

    async fn state(&self, lot: Uuid, kind: ReleaseCheckKind) -> ReleaseCheckState {
        self.reports
            .release_check(lot)
            .await
            .unwrap()
            .unwrap()
            .items
            .into_iter()
            .find(|i| i.kind == kind)
            .unwrap()
            .state
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn specs_are_versioned_and_approved_by_someone_else(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let v1 = fx.draft_spec(vec![]).await;
    let id = v1.spec.id;
    assert_eq!((v1.spec.version, v1.spec.status), (1, SpecStatus::Draft));
    assert_eq!(
        fx.specs.submit(id, fx.tester).await.unwrap().unwrap_err(),
        QualityRefusal::NoCriteria
    );
    assert_eq!(
        fx.specs
            .update(id, 9, content(vec![]), fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::Stale
    );
    let v1 = fx
        .specs
        .update(
            id,
            v1.spec.revision,
            content(vec![numeric("pH", Some("5.5"), None)]),
            fx.tester,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(v1.criteria, vec![numeric("pH", Some("5.5"), None)]);
    fx.specs.submit(id, fx.tester).await.unwrap().unwrap();
    assert_eq!(
        fx.specs
            .update(id, v1.spec.revision, content(vec![]), fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::AlreadySubmitted
    );
    assert_eq!(
        fx.specs
            .approve(id, v1.spec.revision, fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::SelfApproval
    );
    let back = fx
        .specs
        .reject(id, "Thiếu vi sinh".into(), fx.chief)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back.spec.review_notes.as_deref(), Some("Thiếu vi sinh"));
    assert!(back.spec.submitted.is_none());
    let v1 = fx.approve_spec(id).await;
    assert_eq!(v1.spec.status, SpecStatus::Active);
    assert_eq!(v1.spec.approved.as_ref().unwrap().by.id, fx.chief);
    let actions: Vec<DocumentAction> = v1.events.iter().map(|e| e.action).collect();
    assert_eq!(
        actions,
        [
            DocumentAction::Submit,
            DocumentAction::Reject,
            DocumentAction::Submit,
            DocumentAction::Approve
        ]
    );
    assert_eq!(
        fx.specs.delete(id, fx.tester).await.unwrap().unwrap_err(),
        QualityRefusal::WrongStatus("ACTIVE")
    );

    let v2 = fx.specs.copy(id, fx.tester).await.unwrap().unwrap();
    assert_eq!((v2.spec.version, v2.criteria.len()), (2, 1));
    let v2 = fx.approve_spec(v2.spec.id).await;
    let v1 = fx.specs.find(id).await.unwrap().unwrap();
    assert_eq!(v1.spec.status, SpecStatus::Obsolete);
    assert!(v1.events.last().unwrap().reason.is_some());

    let active = fx
        .specs
        .list(
            &SpecFilter {
                q: Some("nia".into()),
                status: Some(SpecStatus::Active),
                ..SpecFilter::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(active.total, 1);
    assert_eq!(active.items[0].id, v2.spec.id);

    let changed = sqlx::query("DELETE FROM item_spec_criteria WHERE spec_id = $1")
        .bind(v2.spec.id)
        .execute(&fx.pool)
        .await
        .unwrap_err();
    assert_eq!(
        changed.as_database_error().unwrap().constraint(),
        Some("chk_item_spec_criteria_locked")
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn review_requests_are_announced_until_decided(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let d = fx.draft_spec(vec![qualitative("Cảm quan")]).await;
    fx.specs
        .submit(d.spec.id, fx.tester)
        .await
        .unwrap()
        .unwrap();
    let notices = PgNotificationRepo::new(fx.pool.clone());
    let facts = || {
        notices.facts(
            NotificationType::QualityPendingReview,
            NotificationEntity::ItemSpec,
            d.spec.id,
        )
    };
    let Some(NotificationFacts::QualityPendingReview { name, body }) = facts().await.unwrap()
    else {
        panic!("thiếu nội dung thông báo");
    };
    assert_eq!(name, "Tiêu chuẩn NIA v1");
    assert!(body.contains("Số chỉ tiêu: 1"), "{body}");
    fx.specs
        .reject(d.spec.id, "Sai".into(), fx.chief)
        .await
        .unwrap()
        .unwrap();
    assert!(facts().await.unwrap().is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn gmp_release_needs_an_approved_passing_report(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let free = fx.lot("L0").await;
    assert_eq!(
        fx.state(free, ReleaseCheckKind::TestReport).await,
        ReleaseCheckState::NotNeeded
    );
    assert_eq!(
        fx.reports
            .create(free, fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::SpecMissing
    );
    assert!(matches!(
        fx.qc(free, QcAction::Release).await,
        LotQcWrite::Done(_)
    ));

    fx.standard_spec().await;
    let lot = fx.lot("L1").await;
    let LotQcWrite::GmpMissing(missing) = fx.qc(lot, QcAction::Release).await else {
        panic!("phải chặn khi thiếu phiếu kiểm nghiệm");
    };
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].kind, ReleaseCheckKind::TestReport);

    let d = fx.reports.create(lot, fx.tester).await.unwrap().unwrap();
    let id = d.report.id;
    assert!(d.report.report_number.starts_with("PKN"));
    assert_eq!(d.results.len(), 2);
    assert_eq!(
        fx.reports
            .create(lot, fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::ReportOpen(d.report.report_number.clone())
    );
    let QualityRefusal::Incomplete(missing) =
        fx.reports.submit(id, fx.tester).await.unwrap().unwrap_err()
    else {
        panic!("phải báo còn thiếu");
    };
    assert_eq!(missing.len(), 5, "{missing:?}");
    let mut unknown = fx.results("100", true);
    unknown.results[0].line_no = 7;
    assert_eq!(
        fx.reports
            .update(id, 1, unknown, fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::UnknownLine(7)
    );
    let d = fx
        .reports
        .update(id, 1, fx.results("100.5", true), fx.tester)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d.results[0].passed, Some(true));
    let d = fx.reports.submit(id, fx.tester).await.unwrap().unwrap();
    assert_eq!(d.report.result, Some(ReevaluationResult::Pass));
    assert_eq!(
        fx.state(lot, ReleaseCheckKind::TestReport).await,
        ReleaseCheckState::Missing
    );
    assert_eq!(
        fx.reports
            .approve(id, d.report.revision, fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::SelfApproval
    );
    let d = fx
        .reports
        .approve(id, d.report.revision, fx.chief)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d.report.status, TestReportStatus::Approved);
    assert_eq!(
        fx.reports
            .cancel(id, "Nhầm".into(), fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::WrongStatus("APPROVED")
    );
    let LotQcWrite::Done(released) = fx.qc(lot, QcAction::Release).await else {
        panic!("đủ hồ sơ thì duyệt được");
    };
    assert_eq!(released.lot.status, LotStatus::Released);

    assert!(matches!(
        fx.qc(lot, QcAction::Retest).await,
        LotQcWrite::Done(_)
    ));
    assert_eq!(
        fx.state(lot, ReleaseCheckKind::TestReport).await,
        ReleaseCheckState::Missing
    );
    fx.report(lot, "99", true).await;
    assert_eq!(
        fx.state(lot, ReleaseCheckKind::TestReport).await,
        ReleaseCheckState::Ok
    );
    let listed = fx
        .reports
        .list(
            &TestReportFilter {
                lot_id: Some(lot),
                status: Some(TestReportStatus::Approved),
                ..TestReportFilter::default()
            },
            PAGE,
        )
        .await
        .unwrap();
    assert_eq!(listed.total, 2);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn a_failed_report_rejects_the_lot(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.standard_spec().await;
    let lot = fx.lot("L1").await;
    let d = fx.report(lot, "98.9", true).await;
    assert_eq!(d.report.result, Some(ReevaluationResult::Fail));
    assert_eq!(d.report.lot.status, LotStatus::Rejected);
    let detail = fx.lots.find(lot).await.unwrap().unwrap();
    let notes = detail.lot.qc_notes.unwrap();
    assert!(notes.ends_with("không đạt: Hàm lượng"), "{notes}");
    assert!(matches!(
        fx.reports
            .create(lot, fx.tester)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::LotWrongStatus(LotStatus::Rejected)
    ));
    fx.qc(lot, QcAction::Hold).await;
    let LotQcWrite::GmpMissing(missing) = fx.qc(lot, QcAction::Release).await else {
        panic!("phiếu không đạt phải chặn duyệt");
    };
    assert_eq!(missing[0].state, ReleaseCheckState::Failed);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn basic_mode_does_not_ask_for_reports(pool: PgPool) {
    let fx = Fx::new(pool).await;
    fx.standard_spec().await;
    let lot = fx.lot("L1").await;
    fx.modes
        .change(OperationMode::Basic, "Chưa lên GMP".into(), fx.chief)
        .await
        .unwrap();
    assert!(
        fx.reports
            .release_check(lot)
            .await
            .unwrap()
            .unwrap()
            .blocking()
            .is_empty()
    );
    assert!(matches!(
        fx.qc(lot, QcAction::Release).await,
        LotQcWrite::Done(_)
    ));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn quality_files_belong_to_an_existing_document(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let file = || {
        let id = Uuid::now_v7();
        NewCoaFile {
            file_id: id,
            destination: "quality".into(),
            file_name: format!("{id}.pdf"),
            original_name: "phieu.pdf".into(),
            mime_type: "application/pdf",
            size: 9,
        }
    };
    let doc = QualityDoc::ItemSpec;
    assert!(
        fx.files
            .attach(doc, Uuid::now_v7(), file(), None, fx.tester)
            .await
            .unwrap()
            .is_none()
    );
    let spec = fx.draft_spec(vec![]).await.spec.id;
    let files = fx
        .files
        .attach(doc, spec, file(), Some("Bản ký".into()), fx.tester)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].notes.as_deref(), Some("Bản ký"));
    assert!(
        fx.files
            .find(doc, spec, files[0].id)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        fx.files
            .find(QualityDoc::LotTestReport, spec, files[0].id)
            .await
            .unwrap()
            .is_none()
    );
    let removed = sqlx::query("DELETE FROM quality_files")
        .execute(&fx.pool)
        .await
        .unwrap_err();
    assert_eq!(
        removed.as_database_error().unwrap().constraint(),
        Some("chk_quality_files_append_only")
    );
}
