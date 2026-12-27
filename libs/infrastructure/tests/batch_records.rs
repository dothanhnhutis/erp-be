use domain::{
    entities::{
        document_event::DocumentAction,
        notification::{NotificationEntity, NotificationType},
        operation_mode::OperationMode,
        production::ProductionOrderStatus,
        quality::{
            DocStatus, ReleaseCheckKind, ReleaseCheckState,
            batch_record::{BatchRecordDetail, BatchStepPlan, StepSection},
            spec::{Criterion, CriterionKind},
        },
        stock::QcAction,
    },
    pagination::PageRequest,
    repositories::{
        bom::{BomRepo, BomWrite},
        notification::{NotificationDispatchRepo, NotificationFacts},
        operation_mode::OperationModeRepo,
        quality::{
            QualityRefusal,
            batch_record::{BatchRecordFilter, BatchRecordNotes, BatchRecordRepo, StepResult},
            test_report::TestReportRepo,
        },
        stock::{LotQcWrite, LotRepo},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        operation_mode::PgOperationModeRepo,
        production::bom::PgBomRepo,
        quality::{batch_record::PgBatchRecordRepo, test_report::PgTestReportRepo},
        stock::lot::PgLotRepo,
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

struct Fx {
    pool: PgPool,
    records: PgBatchRecordRepo,
    worker: Uuid,
    checker: Uuid,
    chief: Uuid,
    item: Uuid,
}

fn plan(section: StepSection, name: &str) -> BatchStepPlan {
    BatchStepPlan {
        section,
        criterion: Criterion {
            name: name.into(),
            method: None,
            kind: CriterionKind::Qualitative,
            min_value: None,
            max_value: None,
            unit: None,
            expected: Some("Đạt".into()),
        },
    }
}

fn ph() -> BatchStepPlan {
    BatchStepPlan {
        section: StepSection::InProcess,
        criterion: Criterion {
            name: "pH".into(),
            method: None,
            kind: CriterionKind::Numeric,
            min_value: Some(Decimal::from(5)),
            max_value: Some(Decimal::from(6)),
            unit: None,
            expected: None,
        },
    }
}

fn ok() -> StepResult {
    StepResult {
        passed: Some(true),
        ..StepResult::default()
    }
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let mut users = Vec::new();
        for name in ["worker", "checker", "chief"] {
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
             is_stock_tracked) SELECT 'BULK', 'Kem nền', 'SEMI_FINISHED', id, TRUE, TRUE, TRUE \
             FROM uoms WHERE code = 'KG' RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        Self {
            records: PgBatchRecordRepo::new(pool.clone()),
            pool,
            worker: users[0],
            checker: users[1],
            chief: users[2],
            item,
        }
    }

    async fn bom(&self) -> Uuid {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO boms (item_id, production_type, version, output_qty, uom_id, uom_code, \
             uom_name, conversion_factor, effective_from, created_by) \
             SELECT $1, 'COMPOUNDING', 1, 100, id, code, name, 1, '2026-01-01', $2 \
             FROM uoms WHERE code = 'KG' RETURNING id",
        )
        .bind(self.item)
        .bind(self.worker)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO bom_phases (bom_id, seq, code) VALUES ($1, 1, 'A'), ($1, 2, 'B')")
            .bind(id)
            .execute(&self.pool)
            .await
            .unwrap();
        id
    }

    async fn activate(&self, bom: Uuid) {
        sqlx::query(
            "UPDATE boms SET status = 'ACTIVE', submitted_at = now(), submitted_by = $2, \
             approved_at = now(), approved_by = $3 WHERE id = $1",
        )
        .bind(bom)
        .bind(self.worker)
        .bind(self.chief)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn order(&self, bom: Uuid, number: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO production_orders (order_number, production_type, item_id, bom_id, \
             batch_no, planned_qty, uom_id, uom_code, uom_name, conversion_factor, \
             planned_start, planned_end, created_by) \
             SELECT $2, 'COMPOUNDING', $3, $1, $2, 100, id, code, name, 1, '2026-12-01', \
             '2026-12-02', $4 FROM uoms WHERE code = 'KG' RETURNING id",
        )
        .bind(bom)
        .bind(number)
        .bind(self.item)
        .bind(self.worker)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn release(&self, order: Uuid) {
        sqlx::query(
            "UPDATE production_orders SET status = 'IN_PROGRESS', released_at = now(), \
             released_by = $2 WHERE id = $1",
        )
        .bind(order)
        .bind(self.worker)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn complete(&self, order: Uuid) {
        sqlx::query(
            "UPDATE production_orders SET status = 'COMPLETED', completed_at = now(), \
             completed_by = $2, produced_qty_base = 97.5 WHERE id = $1",
        )
        .bind(order)
        .bind(self.worker)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn lot(&self, order: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO lots (lot_code, item_id, production_order_id, status, unit_cost_vnd, \
             received_at) VALUES ('TP01', $1, $2, 'QUARANTINE', 1000, now()) RETURNING id",
        )
        .bind(self.item)
        .bind(order)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn record(
        &self,
        d: &BatchRecordDetail,
        line: usize,
        result: StepResult,
        user: Uuid,
    ) -> Result<BatchRecordDetail, QualityRefusal> {
        self.records
            .record_step(d.record.id, d.steps[line].id, result, user)
            .await
            .unwrap()
    }

    async fn check(
        &self,
        d: &BatchRecordDetail,
        line: usize,
        user: Uuid,
    ) -> Result<BatchRecordDetail, QualityRefusal> {
        let step = &d.steps[line];
        let at = step.done.as_ref().map_or(d.record.created_at, |s| s.at);
        self.records
            .check_step(d.record.id, step.id, at, user)
            .await
            .unwrap()
    }

    async fn state(&self, lot: Uuid) -> ReleaseCheckState {
        PgTestReportRepo::new(self.pool.clone())
            .release_check(lot)
            .await
            .unwrap()
            .unwrap()
            .items
            .into_iter()
            .find(|i| i.kind == ReleaseCheckKind::BatchRecord)
            .unwrap()
            .state
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn formula_steps_are_locked_with_the_formula_and_copied_with_it(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let bom = fx.bom().await;
    assert_eq!(fx.records.plan(Uuid::nil()).await.unwrap(), None);
    assert_eq!(fx.records.plan(bom).await.unwrap(), Some(vec![]));

    let steps = vec![
        plan(StepSection::Clearance, "Phòng pha chế"),
        plan(StepSection::Step, "Gia nhiệt pha A"),
        ph(),
    ];
    assert_eq!(
        fx.records
            .replace_plan(bom, 9, steps.clone(), fx.worker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::Stale
    );
    let saved = fx
        .records
        .replace_plan(bom, 1, steps.clone(), fx.worker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved, steps);
    let revision: i32 = sqlx::query_scalar("SELECT revision FROM boms WHERE id = $1")
        .bind(bom)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(revision, 2);

    fx.activate(bom).await;
    let revision: i32 = sqlx::query_scalar("SELECT revision FROM boms WHERE id = $1")
        .bind(bom)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(
        fx.records
            .replace_plan(bom, revision, vec![], fx.worker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::BomLocked
    );
    assert!(
        sqlx::query("DELETE FROM bom_steps WHERE bom_id = $1")
            .bind(bom)
            .execute(&fx.pool)
            .await
            .is_err()
    );

    let boms = PgBomRepo::new(fx.pool.clone());
    let from = "2027-06-01".parse().unwrap();
    let BomWrite::Done(copy) = boms
        .copy(bom, from, fx.worker, &fx.worker.to_string())
        .await
        .unwrap()
    else {
        panic!("không chép được công thức");
    };
    assert_eq!(
        fx.records.plan(copy.bom.id).await.unwrap(),
        Some(steps.clone())
    );
    boms.delete(copy.bom.id, &fx.worker.to_string())
        .await
        .unwrap();
    assert_eq!(fx.records.plan(copy.bom.id).await.unwrap(), None);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn a_record_follows_the_order_from_first_step_to_approval(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let bom = fx.bom().await;
    fx.records
        .replace_plan(
            bom,
            1,
            vec![plan(StepSection::Clearance, "Phòng"), ph()],
            fx.worker,
        )
        .await
        .unwrap()
        .unwrap();
    fx.activate(bom).await;
    let order = fx.order(bom, "MO1").await;
    let create = |user| fx.records.create(order, user);
    assert_eq!(
        create(fx.worker).await.unwrap().unwrap_err(),
        QualityRefusal::OrderWrongStatus(ProductionOrderStatus::Draft)
    );
    assert_eq!(
        fx.records
            .create(Uuid::nil(), fx.worker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::OrderNotFound
    );
    fx.release(order).await;
    let d = create(fx.worker).await.unwrap().unwrap();
    assert!(d.record.record_number.starts_with("HSL"));
    assert_eq!(d.steps.len(), 2);
    assert!(d.steps.iter().all(|s| s.from_bom));
    assert_eq!(
        create(fx.worker).await.unwrap().unwrap_err(),
        QualityRefusal::RecordExists(d.record.record_number.clone())
    );
    let id = d.record.id;
    let lot = fx.lot(order).await;
    assert_eq!(fx.state(lot).await, ReleaseCheckState::Missing);

    assert_eq!(
        fx.check(&d, 0, fx.checker).await.unwrap_err(),
        QualityRefusal::StepNotDone
    );
    let d = fx.record(&d, 0, ok(), fx.worker).await.unwrap();
    assert_eq!(
        fx.check(&d, 0, fx.worker).await.unwrap_err(),
        QualityRefusal::SelfCheck
    );
    let stale = d.clone();
    let measured = |v: i64, observed: Option<&str>| StepResult {
        value: Some(Decimal::from(v)),
        observed: observed.map(Into::into),
        passed: Some(true),
        ..StepResult::default()
    };
    assert!(matches!(
        fx.record(&d, 1, StepResult::default(), fx.worker).await,
        Err(QualityRefusal::Incomplete(_))
    ));
    assert_eq!(
        fx.record(&d, 1, measured(8, None), fx.worker)
            .await
            .unwrap_err(),
        QualityRefusal::FailureUnexplained
    );
    let d = fx
        .record(&d, 1, measured(8, Some("Cao, thêm axit")), fx.worker)
        .await
        .unwrap();
    assert_eq!(d.steps[1].passed, Some(false));
    assert_eq!(d.record.steps_failed, 1);
    let d = fx.check(&d, 1, fx.checker).await.unwrap();
    assert_eq!(d.record.steps_checked, 1);

    assert_eq!(
        fx.record(&d, 1, measured(6, None), fx.worker)
            .await
            .unwrap_err(),
        QualityRefusal::ReasonNeeded
    );
    let fixed = StepResult {
        correction_reason: Some("Ghi nhầm".into()),
        ..measured(6, None)
    };
    let d = fx.record(&d, 1, fixed, fx.worker).await.unwrap();
    assert_eq!(d.steps[1].passed, Some(true));
    assert_eq!(d.steps[1].checked, None);
    assert_eq!(d.steps[1].correction_reason.as_deref(), Some("Ghi nhầm"));

    let d = fx
        .records
        .add_step(id, plan(StepSection::Step, "Lọc"), fx.worker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d.steps[2].line_no, 3);
    let remove = |step| fx.records.remove_step(id, step, fx.worker);
    assert_eq!(
        remove(d.steps[0].id).await.unwrap().unwrap_err(),
        QualityRefusal::StepKept
    );
    let d = remove(d.steps[2].id).await.unwrap().unwrap();
    assert_eq!(d.steps.len(), 2);

    let Err(QualityRefusal::Incomplete(missing)) = fx.records.submit(id, fx.worker).await.unwrap()
    else {
        panic!("gửi duyệt được khi chưa đủ");
    };
    assert_eq!(missing.len(), 3);
    fx.complete(order).await;
    let d = fx.check(&d, 1, fx.checker).await.unwrap();
    let d = fx
        .record(
            &d,
            0,
            StepResult {
                correction_reason: Some("Bổ sung".into()),
                ..ok()
            },
            fx.worker,
        )
        .await
        .unwrap();
    assert_eq!(
        fx.check(&stale, 0, fx.checker).await.unwrap_err(),
        QualityRefusal::Stale
    );
    let d = fx.check(&d, 0, fx.checker).await.unwrap();

    let notes = || BatchRecordNotes {
        yield_notes: Some("Hao hụt thành nồi".into()),
        ..BatchRecordNotes::default()
    };
    assert_eq!(
        fx.records
            .update(id, 9, notes(), fx.worker)
            .await
            .unwrap()
            .unwrap_err(),
        QualityRefusal::Stale
    );
    let d = fx
        .records
        .update(id, d.record.revision, notes(), fx.worker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        d.record.order.produced_qty_base,
        Some("97.5".parse().unwrap())
    );

    let d = fx.records.submit(id, fx.worker).await.unwrap().unwrap();
    assert_eq!(d.record.status, DocStatus::Submitted);
    let facts = PgNotificationRepo::new(fx.pool.clone())
        .facts(
            NotificationType::QualityPendingReview,
            NotificationEntity::BatchRecord,
            id,
        )
        .await
        .unwrap();
    assert!(matches!(
        facts,
        Some(NotificationFacts::QualityPendingReview { name, .. })
            if name == format!("Hồ sơ lô {}", d.record.record_number)
    ));
    let seen = d.record.revision;
    let approve = |revision, user| fx.records.approve(id, revision, user);
    assert_eq!(
        approve(seen, fx.worker).await.unwrap().unwrap_err(),
        QualityRefusal::SelfApproval
    );
    assert_eq!(
        approve(seen, fx.checker).await.unwrap().unwrap_err(),
        QualityRefusal::Participated
    );
    let d = fx
        .records
        .reject(id, "Thiếu giờ".into(), fx.chief)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(d.record.status, DocStatus::Draft);
    assert_eq!(d.record.review_notes.as_deref(), Some("Thiếu giờ"));
    fx.records.submit(id, fx.worker).await.unwrap().unwrap();
    assert_eq!(
        approve(seen, fx.chief).await.unwrap().unwrap_err(),
        QualityRefusal::Stale
    );
    let d = approve(d.record.revision, fx.chief).await.unwrap().unwrap();
    assert_eq!(d.record.status, DocStatus::Approved);
    let actions: Vec<_> = d.events.iter().map(|e| e.action).collect();
    assert_eq!(actions.len(), 4);
    assert!(actions.contains(&DocumentAction::Reject));
    assert_eq!(fx.state(lot).await, ReleaseCheckState::Ok);
    assert_eq!(
        fx.record(&d, 0, ok(), fx.worker).await.unwrap_err(),
        QualityRefusal::WrongStatus("APPROVED")
    );
    assert!(
        sqlx::query("UPDATE batch_record_steps SET observed = 'x' WHERE record_id = $1")
            .bind(id)
            .execute(&fx.pool)
            .await
            .is_err()
    );

    let page = PageRequest {
        page: 1,
        page_size: 20,
    };
    let list = |q: &str, status| BatchRecordFilter {
        q: Some(q.into()),
        status,
        ..BatchRecordFilter::default()
    };
    let hit = |f| {
        let records = fx.records.clone();
        async move { records.list(&f, page).await.unwrap().total }
    };
    assert_eq!(hit(list("mo1", Some(DocStatus::Approved))).await, 1);
    assert_eq!(hit(list("mo1", Some(DocStatus::Draft))).await, 0);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn gmp_holds_the_batch_until_its_record_is_approved(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let bom = fx.bom().await;
    fx.activate(bom).await;
    let order = fx.order(bom, "MO2").await;
    fx.release(order).await;
    fx.complete(order).await;
    let lot = fx.lot(order).await;
    let d = fx.records.create(order, fx.worker).await.unwrap().unwrap();
    let names: Vec<_> = d.steps.iter().map(|s| s.criterion.name.as_str()).collect();
    assert_eq!(names[3..], ["Pha A", "Pha B"]);
    assert!(d.steps.iter().all(|s| !s.from_bom));

    let lots = PgLotRepo::new(fx.pool.clone());
    let release = || lots.change_status(lot, QcAction::Release, fx.chief, None, None, "chief");
    PgOperationModeRepo::new(fx.pool.clone())
        .change(OperationMode::Gmp, "Lên GMP".into(), fx.chief)
        .await
        .unwrap();
    let LotQcWrite::GmpMissing(missing) = release().await.unwrap() else {
        panic!("duyệt được lô khi chưa có hồ sơ");
    };
    assert!(
        missing
            .iter()
            .any(|i| i.kind == ReleaseCheckKind::BatchRecord)
    );
    PgOperationModeRepo::new(fx.pool.clone())
        .change(OperationMode::Basic, "Về Cơ bản".into(), fx.chief)
        .await
        .unwrap();
    assert!(matches!(release().await.unwrap(), LotQcWrite::Done(_)));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn gmp_wants_a_deviation_report_for_failed_steps(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let bom = fx.bom().await;
    fx.records
        .replace_plan(bom, 1, vec![ph()], fx.worker)
        .await
        .unwrap()
        .unwrap();
    fx.activate(bom).await;
    let order = fx.order(bom, "MO3").await;
    fx.release(order).await;
    fx.complete(order).await;
    let d = fx.records.create(order, fx.worker).await.unwrap().unwrap();
    let high = StepResult {
        value: Some(Decimal::from(8)),
        observed: Some("pH cao".into()),
        ..StepResult::default()
    };
    let d = fx.record(&d, 0, high, fx.worker).await.unwrap();
    let d = fx.check(&d, 0, fx.checker).await.unwrap();
    let submit = || fx.records.submit(d.record.id, fx.worker);
    let Err(QualityRefusal::Incomplete(missing)) = submit().await.unwrap() else {
        panic!("gửi duyệt được khi chưa có phiếu sai lệch");
    };
    assert_eq!(missing.len(), 1);
    sqlx::query(
        "INSERT INTO deviations (doc_number, area, severity, title, occurred_on, description, \
         order_id, created_by) VALUES ('SL1', 'PRODUCTION', 'MAJOR', 'pH cao', '2026-12-01', \
         'pH 8', $1, $2)",
    )
    .bind(order)
    .bind(fx.worker)
    .execute(&fx.pool)
    .await
    .unwrap();
    assert!(submit().await.unwrap().is_ok());
}
