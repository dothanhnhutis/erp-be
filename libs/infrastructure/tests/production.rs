use chrono::{Duration, Months, NaiveDate};
use domain::{
    entities::{
        document_event::{DocumentAction, DocumentEventRecord},
        item::ItemType,
        notification::{NotificationEntity, NotificationType},
        package::ScanTarget,
        production::{BomProblem, BomStatus, ProductionOrderStatus, ProductionType},
        production_plan::{PlanAction, PlanStatus},
        stock::{LotStatus, StockDocStatus},
        stock_issue::{IssueType, StockIssueDetail},
        weighing::{WeighingLine, WeighingOutcome, WeighingView},
    },
    repositories::{
        bom::{BomContent, BomPatch, BomRepo, BomWrite, NewBom, NewBomLine, NewBomPhase},
        notification::NotificationDispatchRepo,
        package::{PackagePlan, PackageRepo, PackageWrite},
        production::{CompletionDefaults, ProductionOrderPatch},
        production::{
            CompletionInput, MaterialUsage, NewProductionOrder, NewProductionReturn, NewReturnLine,
            OrderProblem, OrderWrite, ProductionOrderRepo, ReservationProblem, ReservationRequest,
            ReturnLineProblem,
        },
        production_plan::{
            NewPlanLine, PlanInput, PlanLineProblem, PlanPurchaseLine, PlanPurchaseProblem,
            PlanPurchaseWrite, PlanWrite, ProductionPlanRepo,
        },
        stock::{LotEditWrite, LotRepo},
        stock_issue::{
            IssueLinePatch, IssueLineRejection, IssueWrite, NewIssueLine, NewStockIssue,
            NewSubstitute, StockIssueRepo,
        },
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
        weighing::{AbortInput, AbortLine, NewWeighing, WeighingRepo},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        production::{bom::PgBomRepo, order::PgProductionOrderRepo, plan::PgProductionPlanRepo},
        stock::{
            issue::PgStockIssueRepo, lot::PgLotRepo, opening::PgStockOpeningRepo,
            package::PgPackageRepo, weighing::PgWeighingRepo,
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

type OpeningSeed<'a> = (Uuid, Uuid, &'a str, &'a str, &'a str, Option<Uuid>, &'a str);

struct Fx {
    pool: PgPool,
    boms: PgBomRepo,
    orders: PgProductionOrderRepo,
    issues: PgStockIssueRepo,
    maker: Uuid,
    checker: Uuid,
    keeper: Uuid,
    kg: Uuid,
    pcs: Uuid,
    ro: Uuid,
    gly: Uuid,
    nia: Uuid,
    semi: Uuid,
    semi2: Uuid,
    bottle: Uuid,
    carton: Uuid,
    fg: Uuid,
    today: NaiveDate,
}

async fn scalar_id(pool: &PgPool, sql: &'static str, bind: &str) -> Uuid {
    sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_one(pool)
        .await
        .unwrap()
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let mut users = Vec::new();
        for name in ["maker", "checker", "keeper"] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO users (email, username, status, password_hash) \
                 VALUES ($1 || '@test.vn', $1, 'ACTIVE', 'x') RETURNING id",
            )
            .bind(name)
            .fetch_one(&pool)
            .await
            .unwrap();
            users.push(id);
        }
        let kg = scalar_id(&pool, "SELECT id FROM uoms WHERE code = $1", "KG").await;
        let pcs = scalar_id(&pool, "SELECT id FROM uoms WHERE code = $1", "PCS").await;
        type ItemSeed<'a> = (&'a str, &'a str, Uuid, bool, bool, bool, Option<i32>);
        let item = async |(code, t, uom, lot, qc, tracked, shelf): ItemSeed<'_>| -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                 requires_qc, is_stock_tracked, shelf_life_months) \
                 VALUES ($1, $1, $2, $3, $4, $5, $6, $7) RETURNING id",
            )
            .bind(code)
            .bind(t)
            .bind(uom)
            .bind(lot)
            .bind(qc)
            .bind(tracked)
            .bind(shelf)
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let ro = item(("RO", "RAW_MATERIAL", kg, false, false, false, None)).await;
        let gly = item(("GLY", "RAW_MATERIAL", kg, false, false, true, None)).await;
        let nia = item(("NIA", "RAW_MATERIAL", kg, true, false, true, None)).await;
        let semi = item(("SEMI", "SEMI_FINISHED", kg, true, true, true, Some(12))).await;
        let semi2 = item(("SEMI2", "SEMI_FINISHED", kg, true, true, true, None)).await;
        let bottle = item(("BOT", "PACKAGING", pcs, false, false, true, None)).await;
        let carton = item(("BOX", "PACKAGING", pcs, false, false, true, None)).await;
        let fg = item(("FG", "FINISHED_GOOD", pcs, true, false, true, Some(24))).await;

        let loc: Uuid = sqlx::query_scalar(
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        for (prefix, zone_type) in [
            ("R", "RAW_MATERIAL"),
            ("S", "SEMI_FINISHED"),
            ("P", "PACKAGING"),
            ("F", "FINISHED_GOOD"),
        ] {
            let zone: Uuid = sqlx::query_scalar(
                "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
                 VALUES ($1, $2, $2, $3) RETURNING id",
            )
            .bind(loc)
            .bind(prefix)
            .bind(zone_type)
            .fetch_one(&pool)
            .await
            .unwrap();
            for (suffix, bin_type) in [("P", "PRESERVATION"), ("T", "TEMPORARY")] {
                sqlx::query(
                    "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                     VALUES ($1, $2, $2, $3)",
                )
                .bind(zone)
                .bind(format!("{prefix}{suffix}"))
                .bind(bin_type)
                .execute(&pool)
                .await
                .unwrap();
            }
        }
        let today: NaiveDate =
            sqlx::query_scalar("SELECT (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE")
                .fetch_one(&pool)
                .await
                .unwrap();
        Self {
            boms: PgBomRepo::new(pool.clone()),
            orders: PgProductionOrderRepo::new(pool.clone()),
            issues: PgStockIssueRepo::new(pool.clone()),
            pool,
            maker: users[0],
            checker: users[1],
            keeper: users[2],
            kg,
            pcs,
            ro,
            gly,
            nia,
            semi,
            semi2,
            bottle,
            carton,
            fg,
            today,
        }
    }

    async fn revision(&self, bom: Uuid) -> i32 {
        self.boms.find(bom).await.unwrap().unwrap().bom.revision
    }

    fn actor(user: Uuid) -> String {
        user.to_string()
    }

    async fn bin(&self, code: &str) -> Uuid {
        scalar_id(
            &self.pool,
            "SELECT id FROM storage_bins WHERE code = $1",
            code,
        )
        .await
    }

    async fn lot(&self, code: &str) -> Uuid {
        scalar_id(&self.pool, "SELECT id FROM lots WHERE lot_code = $1", code).await
    }

    async fn vendor_lot(&self, item: Uuid, code: &str, expiry: NaiveDate) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO vendor_lots (item_id, vendor_lot_code, expiry_date, expiry_date_precision) \
             VALUES ($1, $2, $3, 'DAY') RETURNING id",
        )
        .bind(item)
        .bind(code)
        .bind(expiry)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn opening(&self, lines: &[OpeningSeed<'_>]) {
        let mut new_lines = Vec::new();
        for (item, uom, bin, qty, lot_code, vendor_lot_id, cost) in lines {
            new_lines.push(NewOpeningLine {
                item_id: *item,
                storage_bin_id: self.bin(bin).await,
                uom_id: *uom,
                qty: dec(qty),
                lot_code: Some((*lot_code).to_owned()),
                vendor_lot_id: *vendor_lot_id,
                lot_status: LotStatus::Released,
                unit_cost_vnd: dec(cost),
                package_count: None,
                notes: None,
            });
        }
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let actor = Self::actor(self.keeper);
        let id = match repo
            .create(
                NewStockOpening {
                    opening_date: self.today,
                    notes: None,
                    created_by: self.keeper,
                    lines: new_lines,
                },
                &actor,
            )
            .await
            .unwrap()
        {
            OpeningWrite::Done(d) => d.opening.id,
            other => panic!("tạo tồn đầu: {other:?}"),
        };
        let OpeningWrite::Done(_) = repo.post(id, self.keeper, &actor).await.unwrap() else {
            panic!("ghi sổ tồn đầu");
        };
    }

    fn line(phase: Option<&str>, item: Uuid, qty: &str, scrap: &str) -> NewBomLine {
        NewBomLine {
            phase_code: phase.map(str::to_owned),
            component_item_id: item,
            uom_id: None,
            qty: dec(qty),
            scrap_rate: dec(scrap),
            notes: None,
        }
    }

    fn phase(code: &str) -> NewBomPhase {
        NewBomPhase { code: code.into() }
    }

    #[allow(clippy::too_many_arguments)]
    async fn bom(
        &self,
        item: Uuid,
        t: ProductionType,
        output: &str,
        yield_rate: &str,
        from: NaiveDate,
        phases: Vec<NewBomPhase>,
        lines: Vec<NewBomLine>,
    ) -> BomWrite<domain::entities::production::BomDetail> {
        self.boms
            .create(
                NewBom {
                    item_id: item,
                    production_type: t,
                    output_qty: dec(output),
                    uom_id: None,
                    yield_rate: dec(yield_rate),
                    effective_from: from,
                    effective_to: None,
                    notes: None,
                    created_by: self.maker,
                    content: BomContent {
                        phases,
                        lines,
                        process_doc: None,
                    },
                },
                &Self::actor(self.maker),
            )
            .await
            .unwrap()
    }

    async fn active_bom(&self, created: BomWrite<domain::entities::production::BomDetail>) -> Uuid {
        let BomWrite::Done(d) = created else {
            panic!("tạo công thức: {created:?}");
        };
        let id = d.bom.id;
        let BomWrite::Done(_) = self
            .boms
            .submit(id, self.maker, &Self::actor(self.maker))
            .await
            .unwrap()
        else {
            panic!("gửi duyệt");
        };
        let BomWrite::Done(d) = self
            .boms
            .approve(
                id,
                self.revision(id).await,
                self.checker,
                &Self::actor(self.checker),
            )
            .await
            .unwrap()
        else {
            panic!("duyệt");
        };
        assert_eq!(d.bom.status, BomStatus::Active);
        id
    }

    async fn order(&self, item: Uuid, qty: &str, batch_no: &str) -> Uuid {
        match self
            .orders
            .create(
                NewProductionOrder {
                    bom_id: None,
                    item_id: Some(item),
                    batch_no: Some(batch_no.into()),
                    market_lot_code: None,
                    planned_qty: dec(qty),
                    uom_id: None,
                    planned_start: self.today,
                    planned_end: self.today + Duration::days(2),
                    notes: None,
                    created_by: self.maker,
                },
                &Self::actor(self.maker),
            )
            .await
            .unwrap()
        {
            OrderWrite::Done(d) => d.order.id,
            other => panic!("tạo lệnh: {other:?}"),
        }
    }

    fn issue_line(item: Uuid, qty: &str) -> NewIssueLine {
        NewIssueLine {
            sales_order_line_id: None,
            item_id: item,
            lot_id: None,
            storage_bin_id: None,
            location_id: None,
            uom_id: None,
            qty: dec(qty),
            material_id: None,
            notes: None,
            substitute: None,
        }
    }

    async fn production_issue(
        &self,
        order: Uuid,
        lines: Vec<NewIssueLine>,
    ) -> IssueWrite<StockIssueDetail> {
        self.issues
            .create(
                NewStockIssue {
                    customer_id: None,
                    sales_order_id: None,
                    ship_address: None,
                    issue_type: IssueType::Production,
                    production_order_id: Some(order),
                    vendor_id: None,
                    counterparty: None,
                    issued_at: None,
                    reason: None,
                    notes: None,
                    created_by: self.keeper,
                    lines,
                },
                &Self::actor(self.keeper),
            )
            .await
            .unwrap()
    }

    async fn reserved(&self, item: Uuid) -> Decimal {
        sqlx::query_scalar(
            "SELECT COALESCE(sum(reserved_qty_base), 0) FROM stock_balances WHERE item_id = $1",
        )
        .bind(item)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn queued(&self, kind: NotificationType, entity_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM outbox_events WHERE topic = 'notification.create' \
             AND payload->>'type' = $1 AND payload->>'entity_id' = $2",
        )
        .bind(kind.as_str())
        .bind(entity_id.to_string())
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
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

fn rejected<T: std::fmt::Debug>(w: OrderWrite<T>) -> Vec<OrderProblem> {
    match w {
        OrderWrite::Rejected(p) => p,
        other => panic!("cần Rejected, nhận {other:?}"),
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
async fn bom_rules_versions_approval_and_cycles(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let maker = Fx::actor(fx.maker);
    let checker = Fx::actor(fx.checker);
    use ProductionType::{Compounding, Packaging};

    let BomWrite::Rejected(p) = fx
        .bom(
            fx.semi,
            Compounding,
            "100",
            "1",
            fx.today,
            vec![Fx::phase("A")],
            vec![
                Fx::line(None, fx.gly, "30", "0"),
                Fx::line(Some("A"), fx.semi, "1", "0"),
                Fx::line(Some("A"), fx.bottle, "1", "0"),
            ],
        )
        .await
    else {
        panic!("cần từ chối");
    };
    assert_eq!(
        p,
        [
            BomProblem::ComponentIsOutput { line: 2 },
            BomProblem::PhaseRequired { line: 1 },
            BomProblem::ComponentTypeNotAllowed {
                line: 3,
                item_type: ItemType::Packaging
            },
        ]
    );
    let BomWrite::Rejected(p) = fx
        .bom(
            fx.fg,
            Packaging,
            "1",
            "1",
            fx.today,
            vec![],
            vec![Fx::line(None, fx.bottle, "1", "0")],
        )
        .await
    else {
        panic!("cần từ chối");
    };
    assert_eq!(p, [BomProblem::NoSemiFinished]);
    let BomWrite::Rejected(p) = fx
        .bom(
            fx.semi,
            Packaging,
            "1",
            "1",
            fx.today,
            vec![],
            vec![Fx::line(None, fx.semi2, "1", "0")],
        )
        .await
    else {
        panic!("cần từ chối");
    };
    assert_eq!(
        p,
        [BomProblem::OutputTypeNotAllowed(ItemType::SemiFinished)]
    );

    let BomWrite::Done(v1) = fx
        .bom(
            fx.semi,
            Compounding,
            "100",
            "0.95",
            fx.today,
            vec![Fx::phase("A"), Fx::phase("B")],
            vec![
                Fx::line(Some("A"), fx.ro, "60", "0"),
                Fx::line(Some("A"), fx.gly, "30", "0"),
                Fx::line(Some("B"), fx.nia, "2", "0"),
                Fx::line(Some("B"), fx.ro, "8", "0"),
            ],
        )
        .await
    else {
        panic!("tạo v1");
    };
    assert_eq!(v1.bom.version, 1);
    assert_eq!(v1.phases.len(), 2);
    assert_eq!(
        v1.lines
            .iter()
            .map(|l| (l.phase_code.clone().unwrap(), l.component.code.clone()))
            .collect::<Vec<_>>(),
        [
            ("A".to_owned(), "RO".to_owned()),
            ("A".into(), "GLY".into()),
            ("B".into(), "NIA".into()),
            ("B".into(), "RO".into()),
        ]
    );
    assert!(!v1.lines[0].is_stock_tracked);
    let v1 = v1.bom.id;
    assert_eq!(
        fx.boms
            .approve(v1, fx.revision(v1).await, fx.checker, &checker)
            .await
            .unwrap(),
        BomWrite::NotSubmitted
    );
    let BomWrite::Done(_) = fx.boms.submit(v1, fx.maker, &maker).await.unwrap() else {
        panic!("gửi duyệt");
    };
    assert_eq!(fx.queued(NotificationType::BomPendingApproval, v1).await, 1);
    let notifications = PgNotificationRepo::new(fx.pool.clone());
    assert!(
        notifications
            .facts(
                NotificationType::BomPendingApproval,
                NotificationEntity::Bom,
                v1
            )
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        fx.boms
            .approve(v1, fx.revision(v1).await, fx.maker, &maker)
            .await
            .unwrap(),
        BomWrite::SelfApproval
    );
    assert_eq!(
        fx.boms
            .update(
                v1,
                1,
                BomPatch {
                    output_qty: Some(dec("200")),
                    ..Default::default()
                },
                &maker
            )
            .await
            .unwrap(),
        BomWrite::AlreadySubmitted
    );
    assert_eq!(
        fx.boms
            .replace_content(
                v1,
                1,
                BomContent {
                    phases: vec![],
                    lines: vec![],
                    process_doc: None,
                },
                &maker
            )
            .await
            .unwrap(),
        BomWrite::AlreadySubmitted
    );
    assert_eq!(
        fx.boms.delete(v1, &maker).await.unwrap(),
        BomWrite::AlreadySubmitted
    );
    assert_eq!(
        fx.boms.submit(v1, fx.maker, &maker).await.unwrap(),
        BomWrite::AlreadySubmitted
    );
    let BomWrite::Done(_) = fx
        .boms
        .reject(v1, fx.checker, "gửi lại".into(), &checker)
        .await
        .unwrap()
    else {
        panic!("trả lại v1");
    };
    let BomWrite::Done(edited) = fx
        .boms
        .update(
            v1,
            fx.boms.find(v1).await.unwrap().unwrap().bom.revision,
            BomPatch {
                notes: Some(Some("đã sửa".into())),
                ..Default::default()
            },
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("sửa sau khi được trả lại");
    };
    assert_eq!(edited.lines.len(), 4);
    let BomWrite::Done(_) = fx.boms.submit(v1, fx.checker, &checker).await.unwrap() else {
        panic!("người khác gửi duyệt");
    };
    assert_eq!(
        fx.boms
            .approve(v1, fx.revision(v1).await, fx.checker, &checker)
            .await
            .unwrap(),
        BomWrite::SelfApproval
    );
    let BomWrite::Done(_) = fx
        .boms
        .reject(v1, fx.checker, "người lập tự gửi".into(), &checker)
        .await
        .unwrap()
    else {
        panic!("trả lại lần hai");
    };
    let BomWrite::Done(_) = fx.boms.submit(v1, fx.maker, &maker).await.unwrap() else {
        panic!("gửi duyệt lại");
    };
    let history = fx.boms.find(v1).await.unwrap().unwrap().events;
    assert_eq!(
        trail(&history),
        [
            (DocumentAction::Submit, None, fx.maker),
            (DocumentAction::Reject, Some("gửi lại".into()), fx.checker),
            (DocumentAction::Submit, None, fx.checker),
            (
                DocumentAction::Reject,
                Some("người lập tự gửi".into()),
                fx.checker
            ),
            (DocumentAction::Submit, None, fx.maker),
        ]
    );
    let refused = sqlx::query("DELETE FROM document_events WHERE id = $1")
        .bind(history[0].id)
        .execute(&fx.pool)
        .await
        .unwrap_err();
    assert_eq!(
        refused.as_database_error().unwrap().constraint(),
        Some("chk_document_events_append_only")
    );
    let seen = fx.revision(v1).await;
    assert_eq!(
        fx.boms
            .approve(v1, seen - 1, fx.checker, &checker)
            .await
            .unwrap(),
        BomWrite::Stale
    );
    let BomWrite::Done(d) = fx
        .boms
        .approve(v1, fx.revision(v1).await, fx.checker, &checker)
        .await
        .unwrap()
    else {
        panic!("duyệt v1");
    };
    assert_eq!(d.bom.status, BomStatus::Active);
    assert_eq!(d.bom.approved_by.unwrap().id, fx.checker);
    assert!(
        notifications
            .facts(
                NotificationType::BomPendingApproval,
                NotificationEntity::Bom,
                v1
            )
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        fx.boms
            .replace_content(
                v1,
                1,
                BomContent {
                    phases: vec![],
                    lines: vec![],
                    process_doc: None,
                },
                &maker
            )
            .await
            .unwrap(),
        BomWrite::WrongStatus(BomStatus::Active)
    ));

    let from_v2 = fx.today + Duration::days(10);
    let BomWrite::Done(v2) = fx.boms.copy(v1, from_v2, fx.maker, &maker).await.unwrap() else {
        panic!("chép v2");
    };
    assert_eq!(v2.bom.version, 2);
    assert_eq!(v2.lines.len(), 4);
    assert_eq!(v2.lines[2].phase_code.as_deref(), Some("B"));
    let v2 = fx.active_bom(BomWrite::Done(v2)).await;
    let v1_after = fx.boms.find(v1).await.unwrap().unwrap();
    assert_eq!(v1_after.bom.effective_to, Some(from_v2));
    let BomWrite::Overlap(early) = fx
        .boms
        .copy(v1, fx.today + Duration::days(5), fx.maker, &maker)
        .await
        .unwrap()
    else {
        panic!("chép bản bắt đầu trước v2 phải bị chặn ngay");
    };
    assert_eq!(early.iter().map(|b| b.id).collect::<Vec<_>>(), [v2]);
    let BomWrite::Done(v3) = fx
        .boms
        .copy(v1, fx.today + Duration::days(15), fx.maker, &maker)
        .await
        .unwrap()
    else {
        panic!("chép v3");
    };
    assert_eq!(v3.supersedes.iter().map(|p| p.id).collect::<Vec<_>>(), [v2]);
    let BomWrite::Overlap(moved) = fx
        .boms
        .update(
            v3.bom.id,
            fx.revision(v3.bom.id).await,
            BomPatch {
                effective_from: Some(fx.today + Duration::days(10)),
                ..Default::default()
            },
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("dời ngày v3 trùng v2 phải bị chặn");
    };
    assert_eq!(moved.iter().map(|b| b.id).collect::<Vec<_>>(), [v2]);
    let BomWrite::Done(_) = fx.boms.submit(v3.bom.id, fx.maker, &maker).await.unwrap() else {
        panic!("gửi v3");
    };
    let BomWrite::Done(v4) = fx
        .boms
        .copy(v1, fx.today + Duration::days(20), fx.maker, &maker)
        .await
        .unwrap()
    else {
        panic!("chép v4");
    };
    let v4 = fx.active_bom(BomWrite::Done(v4)).await;
    assert_eq!(
        fx.boms.find(v2).await.unwrap().unwrap().bom.effective_to,
        Some(fx.today + Duration::days(20))
    );
    let BomWrite::Overlap(blocking) = fx
        .boms
        .approve(
            v3.bom.id,
            fx.revision(v3.bom.id).await,
            fx.checker,
            &checker,
        )
        .await
        .unwrap()
    else {
        panic!("cần chồng hiệu lực");
    };
    assert_eq!(blocking.iter().map(|b| b.id).collect::<Vec<_>>(), [v4]);
    let BomWrite::Done(_) = fx
        .boms
        .reject(v3.bom.id, fx.checker, "sai ngày".into(), &checker)
        .await
        .unwrap()
    else {
        panic!("trả lại");
    };
    let back = fx.boms.find(v3.bom.id).await.unwrap().unwrap().bom;
    assert!(back.submitted_at.is_none());
    assert_eq!(back.review_notes.as_deref(), Some("sai ngày"));
    let BomWrite::Done(()) = fx.boms.delete(v3.bom.id, &maker).await.unwrap() else {
        panic!("xoá nháp");
    };

    fx.active_bom(
        fx.bom(
            fx.semi2,
            Compounding,
            "10",
            "1",
            fx.today,
            vec![Fx::phase("A")],
            vec![Fx::line(Some("A"), fx.semi, "5", "0")],
        )
        .await,
    )
    .await;
    let cycle = fx
        .bom(
            fx.semi,
            Compounding,
            "10",
            "1",
            fx.today + Duration::days(30),
            vec![Fx::phase("A")],
            vec![Fx::line(Some("A"), fx.semi2, "5", "0")],
        )
        .await;
    assert_eq!(cycle, BomWrite::Cycle);

    let BomWrite::Done(d) = fx.boms.obsolete(v2, fx.checker, &checker).await.unwrap() else {
        panic!("ngưng");
    };
    assert_eq!(d.bom.status, BomStatus::Obsolete);
    assert!(matches!(
        fx.boms.obsolete(v2, fx.checker, &checker).await.unwrap(),
        BomWrite::WrongStatus(BomStatus::Obsolete)
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn compounding_order_reserves_issues_returns_and_completes(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let maker = Fx::actor(fx.maker);
    let keeper = Fx::actor(fx.keeper);
    let g2_vl = fx
        .vendor_lot(fx.gly, "VG2", fx.today + Duration::days(200))
        .await;
    let nia_vl = fx
        .vendor_lot(fx.nia, "VN1", fx.today + Duration::days(300))
        .await;
    fx.opening(&[
        (fx.gly, fx.kg, "RP", "100", "G1", None, "1000"),
        (fx.gly, fx.kg, "RP", "30", "G2", Some(g2_vl), "2000"),
        (fx.nia, fx.kg, "RP", "10", "N1", Some(nia_vl), "5000"),
    ])
    .await;
    fx.active_bom(
        fx.bom(
            fx.semi,
            ProductionType::Compounding,
            "100",
            "0.95",
            fx.today,
            vec![Fx::phase("A"), Fx::phase("B")],
            vec![
                Fx::line(Some("A"), fx.ro, "60", "0"),
                Fx::line(Some("A"), fx.gly, "30", "0"),
                Fx::line(Some("B"), fx.nia, "2", "0"),
            ],
        )
        .await,
    )
    .await;
    let order = fx.order(fx.semi, "200", "BTP-001").await;
    assert!(matches!(
        fx.orders
            .create(
                NewProductionOrder {
                    bom_id: None,
                    item_id: Some(fx.semi),
                    batch_no: Some("G1".into()),
                    market_lot_code: None,
                    planned_qty: dec("1"),
                    uom_id: None,
                    planned_start: fx.today,
                    planned_end: fx.today,
                    notes: None,
                    created_by: fx.maker,
                },
                &maker,
            )
            .await
            .unwrap(),
        OrderWrite::Rejected(p) if p == [OrderProblem::BatchNoTaken]
    ));
    assert_eq!(
        fx.production_issue(order, vec![Fx::issue_line(fx.gly, "1")])
            .await,
        IssueWrite::OrderNotOpen(ProductionOrderStatus::Draft)
    );

    let OrderWrite::Done(out) = fx
        .orders
        .release(order, fx.maker, vec![], &maker)
        .await
        .unwrap()
    else {
        panic!("phát lệnh");
    };
    assert!(out.shortages.is_empty(), "{:?}", out.shortages);
    let d = &out.detail;
    assert_eq!(d.order.status, ProductionOrderStatus::Released);
    assert_eq!(d.phases.len(), 2);
    let req: Vec<(String, Decimal)> = d
        .materials
        .iter()
        .map(|m| (m.item.code.clone(), m.required_qty_base))
        .collect();
    assert_eq!(
        req,
        [
            ("RO".to_owned(), dec("126.315790")),
            ("GLY".into(), dec("63.157895")),
            ("NIA".into(), dec("4.210527")),
        ]
    );
    let gly_res: Vec<(String, Decimal)> = d
        .reservations
        .iter()
        .map(|r| (r.lot.lot_code.clone(), r.qty_base))
        .collect();
    assert_eq!(
        gly_res,
        [
            ("G1".to_owned(), dec("33.157895")),
            ("G2".into(), dec("30")),
        ]
    );
    assert_eq!(fx.reserved(fx.gly).await, dec("63.157895"));
    assert_eq!(
        fx.queued(NotificationType::ProductionOrderReleased, order)
            .await,
        1
    );
    assert_eq!(
        fx.queued(NotificationType::ProductionShortage, order).await,
        0
    );

    let sale = fx
        .issues
        .create(
            NewStockIssue {
                customer_id: None,
                sales_order_id: None,
                ship_address: None,
                issue_type: IssueType::Sale,
                production_order_id: None,
                vendor_id: None,
                counterparty: Some("Khách".into()),
                issued_at: None,
                reason: None,
                notes: None,
                created_by: fx.keeper,
                lines: vec![Fx::issue_line(fx.gly, "70")],
            },
            &keeper,
        )
        .await
        .unwrap();
    assert_eq!(
        sale,
        IssueWrite::LinesRejected(vec![(
            1,
            IssueLineRejection::NotEnoughStock {
                available: dec("66.842105")
            }
        )])
    );

    let n1 = fx.lot("N1").await;
    let rp = fx.bin("RP").await;
    let problems = rejected(
        fx.orders
            .reserve(
                order,
                fx.maker,
                vec![ReservationRequest {
                    lot_id: n1,
                    storage_bin_id: rp,
                    qty_base: dec("5"),
                }],
                &maker,
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        problems,
        [OrderProblem::Reservation {
            index: 1,
            problem: ReservationProblem::ExceedsRequirement {
                remaining: dec("4.210527")
            }
        }]
    );
    let OrderWrite::Done(out) = fx
        .orders
        .reserve(
            order,
            fx.maker,
            vec![ReservationRequest {
                lot_id: n1,
                storage_bin_id: rp,
                qty_base: dec("4.210527"),
            }],
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("giữ NIA");
    };
    assert_eq!(out.detail.reservations.len(), 3);

    let IssueWrite::LinesRejected(r) = fx
        .production_issue(
            order,
            vec![
                Fx::issue_line(fx.gly, "63.158"),
                Fx::issue_line(fx.bottle, "1"),
            ],
        )
        .await
    else {
        panic!("cần từ chối dòng ngoài định mức");
    };
    assert_eq!(r, [(2, IssueLineRejection::MaterialRequired)]);
    let IssueWrite::Done(gi) = fx
        .production_issue(
            order,
            vec![
                Fx::issue_line(fx.gly, "63.158"),
                NewIssueLine {
                    lot_id: Some(n1),
                    storage_bin_id: Some(rp),
                    ..Fx::issue_line(fx.nia, "4.211")
                },
            ],
        )
        .await
    else {
        panic!("tạo phiếu xuất");
    };
    let picked: Vec<(String, Decimal)> = gi
        .lines
        .iter()
        .map(|l| (l.lot.lot_code.clone(), l.qty_base))
        .collect();
    assert_eq!(
        picked,
        [
            ("G2".to_owned(), dec("30")),
            ("G1".into(), dec("33.158")),
            ("N1".into(), dec("4.211")),
        ]
    );
    assert!(gi.lines.iter().all(|l| l.material_id.is_some()));
    let gi_id = gi.issue.id;
    let IssueWrite::LinesRejected(r) = fx.issues.post(gi_id, fx.keeper, &keeper).await.unwrap()
    else {
        panic!("cần cân");
    };
    assert_eq!(
        r,
        [
            (1, IssueLineRejection::NotWeighed),
            (2, IssueLineRejection::NotWeighed),
            (3, IssueLineRejection::NotWeighed),
        ]
    );
    let checker = Fx::actor(fx.checker);
    assert_eq!(
        fx.issues
            .weigh_line(gi_id, gi.lines[0].id, fx.maker, None, dec("31"), &maker)
            .await
            .unwrap(),
        IssueWrite::LinesRejected(vec![(
            1,
            IssueLineRejection::NotEnoughStock {
                available: dec("30")
            }
        )])
    );
    for line in &gi.lines {
        assert_eq!(
            fx.issues
                .verify_line(gi_id, line.id, fx.checker, &checker)
                .await
                .unwrap(),
            IssueWrite::LinesRejected(vec![(line.line_no, IssueLineRejection::NotWeighed)])
        );
        let IssueWrite::Done(_) = fx
            .issues
            .weigh_line(gi_id, line.id, fx.maker, None, line.qty, &maker)
            .await
            .unwrap()
        else {
            panic!("cân");
        };
        assert_eq!(
            fx.issues
                .verify_line(gi_id, line.id, fx.maker, &maker)
                .await
                .unwrap(),
            IssueWrite::LinesRejected(vec![(line.line_no, IssueLineRejection::VerifierIsWeigher)])
        );
    }
    let IssueWrite::LinesRejected(r) = fx.issues.post(gi_id, fx.keeper, &keeper).await.unwrap()
    else {
        panic!("cần xác nhận cân");
    };
    assert_eq!(r.len(), 3);
    assert!(r.iter().all(|(_, x)| *x == IssueLineRejection::NotVerified));
    for line in &gi.lines {
        let IssueWrite::Done(_) = fx
            .issues
            .verify_line(gi_id, line.id, fx.checker, &checker)
            .await
            .unwrap()
        else {
            panic!("xác nhận cân");
        };
    }
    let IssueWrite::Done(posted) = fx.issues.post(gi_id, fx.keeper, &keeper).await.unwrap() else {
        panic!("ghi sổ xuất");
    };
    assert!(
        posted
            .lines
            .iter()
            .all(|l| l.verified_by.is_some() && l.weighed_by.is_some())
    );
    assert_eq!(fx.reserved(fx.gly).await, Decimal::ZERO);
    assert_eq!(fx.reserved(fx.nia).await, Decimal::ZERO);
    let d = fx.orders.find(order).await.unwrap().unwrap();
    assert_eq!(d.order.status, ProductionOrderStatus::InProgress);
    assert!(d.reservations.is_empty());
    assert_eq!(d.issues.len(), 1);

    let g1 = fx.lot("G1").await;
    let ret = |qty: &str| NewProductionReturn {
        returned_at: None,
        notes: None,
        lines: vec![NewReturnLine {
            material_id: None,
            lot_id: g1,
            storage_bin_id: rp,
            uom_id: None,
            qty: dec(qty),
            notes: None,
        }],
        user_id: fx.keeper,
    };
    assert_eq!(
        rejected(
            fx.orders
                .create_return(order, ret("40"), &keeper)
                .await
                .unwrap()
        ),
        [OrderProblem::ReturnLine {
            line: 1,
            problem: ReturnLineProblem::ExceedsIssued {
                available: dec("33.158")
            }
        }]
    );
    let OrderWrite::Done(d) = fx
        .orders
        .create_return(order, ret("3.158"), &keeper)
        .await
        .unwrap()
    else {
        panic!("trả vật tư");
    };
    let gly = d.materials.iter().find(|m| m.item.code == "GLY").unwrap();
    assert_eq!(gly.issued_qty_base, dec("63.158"));
    assert_eq!(gly.returned_qty_base, dec("3.158"));
    assert_eq!(d.returns.len(), 1);
    let rt = d.returns[0].id;
    let shift_cost = async |delta: &str| {
        sqlx::query("UPDATE lots SET unit_cost_vnd = unit_cost_vnd + $2 WHERE id = $1")
            .bind(g1)
            .bind(dec(delta))
            .execute(&fx.pool)
            .await
            .unwrap();
    };
    shift_cost("100").await;
    let OrderWrite::Done(d) = fx
        .orders
        .cancel_return(order, rt, fx.keeper, "nhầm".into(), &keeper)
        .await
        .unwrap()
    else {
        panic!("huỷ phiếu trả");
    };
    shift_cost("-100").await;
    let corrected: Vec<Decimal> = sqlx::query_scalar(
        "SELECT value_vnd FROM inventory_movements WHERE corrects_movement_id IS NOT NULL \
         AND production_return_line_id IS NOT NULL",
    )
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(corrected, [dec("-315.80")]);
    assert_eq!(
        d.materials
            .iter()
            .find(|m| m.item.code == "GLY")
            .unwrap()
            .returned_qty_base,
        Decimal::ZERO
    );
    let OrderWrite::Done(_) = fx
        .orders
        .create_return(order, ret("3.158"), &keeper)
        .await
        .unwrap()
    else {
        panic!("trả lại");
    };

    let IssueWrite::Done(draft) = fx
        .production_issue(order, vec![Fx::issue_line(fx.gly, "1")])
        .await
    else {
        panic!("nháp");
    };
    let complete = |bin: Uuid| CompletionInput {
        produced_qty: dec("190"),
        uom_id: None,
        storage_bin_id: bin,
        completed_at: None,
        mfg_date: None,
        expiry_date: None,
        market_lot_code: None,
        package_count: Some(4),
        materials: vec![],
        notes: None,
        user_id: fx.maker,
    };
    let sp = fx.bin("SP").await;
    let st = fx.bin("ST").await;
    let problems = rejected(
        fx.orders
            .complete(order, complete(sp), &maker)
            .await
            .unwrap(),
    );
    assert_eq!(
        problems,
        [
            OrderProblem::DraftIssues(vec![draft.issue.issue_number.clone()]),
            OrderProblem::BinTypeNotAllowed(domain::entities::warehouse::BinType::Temporary),
        ]
    );
    let IssueWrite::Done(()) = fx.issues.delete(draft.issue.id, &keeper).await.unwrap() else {
        panic!("xoá nháp");
    };
    let OrderWrite::Done(d) = fx
        .orders
        .complete(order, complete(st), &maker)
        .await
        .unwrap()
    else {
        panic!("hoàn thành");
    };
    assert_eq!(d.order.status, ProductionOrderStatus::Completed);
    assert_eq!(d.order.produced_qty_base, Some(dec("190")));
    let receipt = d.receipt.unwrap();
    assert_eq!(receipt.lot.lot_code, "BTP-001");
    assert_eq!(receipt.lot.status, LotStatus::Quarantine);
    assert_eq!(receipt.mfg_date, Some(fx.today));
    let expiry = receipt.lot.expiry.unwrap();
    assert_eq!(
        expiry.date(),
        fx.today.checked_add_months(Months::new(12)).unwrap()
    );
    let (issued, returned): (Decimal, Decimal) = sqlx::query_as(
        "SELECT COALESCE(-sum(m.value_vnd) FILTER (WHERE m.issue_line_id IS NOT NULL), 0), \
                COALESCE(sum(m.value_vnd) FILTER (WHERE m.production_return_line_id IS NOT NULL), 0) \
         FROM inventory_movements m \
         WHERE m.movement_type <> 'COST_ADJUSTMENT'",
    )
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(issued, dec("114213.00"));
    assert_eq!(returned, dec("3158.00"));
    assert_eq!(
        receipt.unit_cost_vnd,
        ((issued - returned) / dec("190")).round_dp(6)
    );
    let packages: i64 =
        sqlx::query_scalar("SELECT count(*) FROM packages WHERE production_receipt_id = $1")
            .bind(receipt.id)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert_eq!(packages, 4);
    let PackageWrite::Done(split) = PgPackageRepo::new(fx.pool.clone())
        .replace(receipt.lot.id, PackagePlan::Count(5), fx.keeper, &keeper)
        .await
        .unwrap()
    else {
        panic!("chia lại thùng lô sản xuất");
    };
    assert_eq!(split.len(), 5);
    assert_eq!(
        split.iter().map(|p| p.qty_base).sum::<Decimal>(),
        dec("190")
    );
    let lots = PgLotRepo::new(fx.pool.clone());
    assert_eq!(
        lots.set_dates(receipt.lot.id, fx.today, Some(fx.today), &maker)
            .await
            .unwrap(),
        LotEditWrite::ExpiryNotAfterMfg
    );
    assert_eq!(
        lots.set_dates(receipt.lot.id, fx.today + Duration::days(1), None, &maker)
            .await
            .unwrap(),
        LotEditWrite::MfgAfterReceived(fx.today)
    );
    let new_expiry = fx.today + Duration::days(300);
    let LotEditWrite::Done(lot) = lots
        .set_dates(receipt.lot.id, fx.today, Some(new_expiry), &maker)
        .await
        .unwrap()
    else {
        panic!("sửa HSD");
    };
    assert_eq!(lot.lot.expiry.unwrap().date(), new_expiry);
    assert_eq!(
        lots.set_dates(g1, fx.today, None, &maker).await.unwrap(),
        LotEditWrite::NotProduced
    );
    let movement: (String, Decimal) = sqlx::query_as(
        "SELECT movement_type, qty_base FROM inventory_movements WHERE production_receipt_id = $1",
    )
    .bind(receipt.id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(movement, ("PRODUCTION_IN".into(), dec("190")));
    assert_eq!(fx.queued(NotificationType::LotQcPending, order).await, 1);
    assert!(
        PgNotificationRepo::new(fx.pool.clone())
            .facts(
                NotificationType::LotQcPending,
                NotificationEntity::ProductionOrder,
                order
            )
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        fx.production_issue(order, vec![Fx::issue_line(fx.gly, "1")])
            .await,
        IssueWrite::OrderNotOpen(ProductionOrderStatus::Completed)
    );
    assert_eq!(
        fx.issues
            .cancel(gi_id, fx.keeper, "x".into(), &keeper)
            .await
            .unwrap(),
        IssueWrite::OrderNotOpen(ProductionOrderStatus::Completed)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn packaging_order_shortage_reconciliation_expiry_and_cancel(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let maker = Fx::actor(fx.maker);
    let keeper = Fx::actor(fx.keeper);
    let semi_expiry = fx.today + Duration::days(100);
    let svl = fx.vendor_lot(fx.semi, "VS1", semi_expiry).await;
    fx.opening(&[
        (fx.semi, fx.kg, "SP", "50", "S1", Some(svl), "200000"),
        (fx.bottle, fx.pcs, "PP", "800", "B1", None, "1500"),
        (fx.carton, fx.pcs, "PP", "2000", "C1", None, "800"),
    ])
    .await;
    fx.active_bom(
        fx.bom(
            fx.fg,
            ProductionType::Packaging,
            "1",
            "1",
            fx.today,
            vec![],
            vec![
                Fx::line(None, fx.semi, "0.03", "0.02"),
                Fx::line(None, fx.bottle, "1", "0.005"),
                Fx::line(None, fx.carton, "1", "0"),
            ],
        )
        .await,
    )
    .await;
    let order = fx.order(fx.fg, "1000", "TP-001").await;
    let s1 = fx.lot("S1").await;
    let sp = fx.bin("SP").await;

    sqlx::query("UPDATE lots SET retest_date = $2 WHERE id = $1")
        .bind(s1)
        .bind(fx.today)
        .execute(&fx.pool)
        .await
        .unwrap();
    let problems = rejected(
        fx.orders
            .release(
                order,
                fx.maker,
                vec![ReservationRequest {
                    lot_id: s1,
                    storage_bin_id: sp,
                    qty_base: dec("30.612245"),
                }],
                &maker,
            )
            .await
            .unwrap(),
    );
    assert_eq!(
        problems,
        [OrderProblem::Reservation {
            index: 1,
            problem: ReservationProblem::LotRetestDue,
        }]
    );
    sqlx::query("UPDATE lots SET retest_date = $2 WHERE id = $1")
        .bind(s1)
        .bind(fx.today + Duration::days(30))
        .execute(&fx.pool)
        .await
        .unwrap();

    let OrderWrite::Done(out) = fx
        .orders
        .release(
            order,
            fx.maker,
            vec![ReservationRequest {
                lot_id: s1,
                storage_bin_id: sp,
                qty_base: dec("30.612245"),
            }],
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("phát lệnh");
    };
    let req: Vec<(String, Decimal)> = out
        .detail
        .materials
        .iter()
        .map(|m| (m.item.code.clone(), m.required_qty_base))
        .collect();
    assert_eq!(
        req,
        [
            ("SEMI".to_owned(), dec("30.612245")),
            ("BOT".into(), dec("1006")),
            ("BOX".into(), dec("1000")),
        ]
    );
    assert!(out.detail.phases.is_empty());
    let short: Vec<(String, Decimal)> = out
        .shortages
        .iter()
        .map(|s| (s.item.code.clone(), s.short_qty_base))
        .collect();
    assert_eq!(short, [("BOT".to_owned(), dec("206"))]);
    assert_eq!(
        fx.queued(NotificationType::ProductionShortage, order).await,
        1
    );
    let notifications = PgNotificationRepo::new(fx.pool.clone());
    let Some(domain::repositories::notification::NotificationFacts::ProductionShortage {
        shortages,
        ..
    }) = notifications
        .facts(
            NotificationType::ProductionShortage,
            NotificationEntity::ProductionOrder,
            order,
        )
        .await
        .unwrap()
    else {
        panic!("cần dữ kiện thiếu hàng");
    };
    assert_eq!(shortages[0].short_qty_base, dec("206"));

    let IssueWrite::Done(gi) = fx
        .production_issue(
            order,
            vec![
                NewIssueLine {
                    lot_id: Some(s1),
                    ..Fx::issue_line(fx.semi, "30.612")
                },
                Fx::issue_line(fx.bottle, "800"),
                Fx::issue_line(fx.carton, "1000"),
            ],
        )
        .await
    else {
        panic!("tạo phiếu xuất");
    };
    let IssueWrite::Done(_) = fx
        .issues
        .post(gi.issue.id, fx.keeper, &keeper)
        .await
        .unwrap()
    else {
        panic!("ghi sổ xuất");
    };
    assert_eq!(fx.reserved(fx.semi).await, dec("0.000245"));

    let materials = fx.orders.find(order).await.unwrap().unwrap().materials;
    let id_of = |code: &str| materials.iter().find(|m| m.item.code == code).unwrap().id;
    let usage = |code: &str, used: &str, damaged: &str, notes: Option<&str>| MaterialUsage {
        material_id: id_of(code),
        used_qty_base: Some(dec(used)),
        damaged_qty_base: Some(dec(damaged)),
        notes: notes.map(str::to_owned),
    };
    let input = |materials: Vec<MaterialUsage>| CompletionInput {
        produced_qty: dec("790"),
        uom_id: None,
        storage_bin_id: sp,
        completed_at: None,
        mfg_date: None,
        expiry_date: None,
        market_lot_code: None,
        package_count: None,
        materials,
        notes: None,
        user_id: fx.maker,
    };
    let fp = fx.bin("FP").await;
    let with_bin = |mut i: CompletionInput| {
        i.storage_bin_id = fp;
        i
    };
    let lines: std::collections::HashMap<String, i32> = materials
        .iter()
        .map(|m| (m.item.code.clone(), m.line_no))
        .collect();
    assert_eq!(
        rejected(
            fx.orders
                .complete(order, input(vec![]), &maker)
                .await
                .unwrap()
        ),
        [
            OrderProblem::UsageRequired {
                line_no: lines["BOT"]
            },
            OrderProblem::UsageRequired {
                line_no: lines["BOX"]
            },
            OrderProblem::ZoneMismatch,
        ]
    );
    assert_eq!(
        rejected(
            fx.orders
                .complete(
                    order,
                    with_bin(input(vec![
                        usage("BOT", "790", "5", None),
                        usage("BOX", "790", "0", Some(" ")),
                    ])),
                    &maker
                )
                .await
                .unwrap()
        ),
        [
            OrderProblem::VarianceNotesRequired {
                line_no: lines["BOT"],
                variance: dec("5")
            },
            OrderProblem::VarianceNotesRequired {
                line_no: lines["BOX"],
                variance: dec("210")
            },
        ]
    );
    let defaults = fx
        .orders
        .completion_defaults(order, Some(fx.today))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        defaults,
        CompletionDefaults {
            production_type: ProductionType::Packaging,
            shelf_life_months: Some(24),
            bulk_expiry_min: Some(semi_expiry),
            mfg_date: fx.today,
            expiry_date: Some(semi_expiry),
            market_lot_code: None,
        }
    );
    assert_eq!(
        fx.orders
            .update(
                order,
                ProductionOrderPatch {
                    planned_qty: Some(dec("1")),
                    ..Default::default()
                },
                &maker
            )
            .await
            .unwrap(),
        OrderWrite::WrongStatus(ProductionOrderStatus::InProgress)
    );
    let OrderWrite::Done(d) = fx
        .orders
        .update(
            order,
            ProductionOrderPatch {
                market_lot_code: Some(Some("2612A".into())),
                ..Default::default()
            },
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("đặt số lô thị trường");
    };
    assert_eq!(d.order.market_lot_code.as_deref(), Some("2612A"));
    let usages = || {
        vec![
            usage("BOT", "790", "5", Some("5 chai thất lạc")),
            usage("BOX", "790", "0", Some("210 hộp chưa dùng, trả sau")),
        ]
    };
    assert_eq!(
        rejected(
            fx.orders
                .complete(
                    order,
                    CompletionInput {
                        expiry_date: Some(semi_expiry + Duration::days(1)),
                        ..with_bin(input(usages()))
                    },
                    &maker
                )
                .await
                .unwrap()
        ),
        [OrderProblem::ExpiryAfterBulk(semi_expiry)]
    );
    let OrderWrite::Done(d) = fx
        .orders
        .complete(order, with_bin(input(usages())), &maker)
        .await
        .unwrap()
    else {
        panic!("hoàn thành");
    };
    let receipt = d.receipt.unwrap();
    let lots = PgLotRepo::new(fx.pool.clone());
    let fg_lot = lots.find(receipt.lot.id).await.unwrap().unwrap().lot;
    assert_eq!(fg_lot.market_lot_code.as_deref(), Some("2612A"));
    assert_eq!(fg_lot.production_order_id, Some(order));
    assert_eq!(
        lots.set_dates(
            receipt.lot.id,
            fx.today,
            Some(semi_expiry + Duration::days(1)),
            &maker
        )
        .await
        .unwrap(),
        LotEditWrite::ExpiryAfterBulk(semi_expiry)
    );
    let LotEditWrite::Done(l) = lots
        .set_market_lot_code(receipt.lot.id, Some("2612B".into()), &maker)
        .await
        .unwrap()
    else {
        panic!("đổi số lô thị trường");
    };
    assert_eq!(l.lot.market_lot_code.as_deref(), Some("2612B"));
    assert_eq!(
        lots.set_market_lot_code(s1, None, &maker).await.unwrap(),
        LotEditWrite::NotProduced
    );
    assert_eq!(receipt.lot.status, LotStatus::Released);
    assert_eq!(receipt.lot.expiry.unwrap().date(), semi_expiry);
    let bot = d.materials.iter().find(|m| m.item.code == "BOT").unwrap();
    assert_eq!(bot.used_qty_base, Some(dec("790")));
    assert_eq!(bot.variance_notes.as_deref(), Some("5 chai thất lạc"));
    assert_eq!(fx.reserved(fx.semi).await, Decimal::ZERO);
    assert_eq!(fx.queued(NotificationType::LotQcPending, order).await, 0);

    let order2 = fx.order(fx.fg, "100", "TP-002").await;
    let OrderWrite::Done(_) = fx
        .orders
        .release(order2, fx.maker, vec![], &maker)
        .await
        .unwrap()
    else {
        panic!("phát lệnh 2");
    };
    let IssueWrite::Done(gi2) = fx
        .production_issue(order2, vec![Fx::issue_line(fx.carton, "10")])
        .await
    else {
        panic!("xuất lệnh 2");
    };
    let IssueWrite::Done(_) = fx
        .issues
        .post(gi2.issue.id, fx.keeper, &keeper)
        .await
        .unwrap()
    else {
        panic!("ghi sổ lệnh 2");
    };
    assert!(fx.reserved(fx.carton).await > Decimal::ZERO);
    assert_eq!(
        rejected(
            fx.orders
                .cancel(order2, fx.maker, "đổi kế hoạch".into(), &maker)
                .await
                .unwrap()
        ),
        [OrderProblem::MaterialsNotReturned(vec![(
            "BOX".into(),
            dec("10")
        )])]
    );
    let IssueWrite::Done(_) = fx
        .issues
        .cancel(gi2.issue.id, fx.keeper, "huỷ theo lệnh".into(), &keeper)
        .await
        .unwrap()
    else {
        panic!("huỷ phiếu xuất");
    };
    let OrderWrite::Done(d) = fx
        .orders
        .cancel(order2, fx.maker, "đổi kế hoạch".into(), &maker)
        .await
        .unwrap()
    else {
        panic!("huỷ lệnh");
    };
    assert_eq!(recall_jobs(&fx.pool, order2).await, ["PRODUCTION_ORDER"]);
    assert_eq!(d.order.status, ProductionOrderStatus::Cancelled);
    assert!(d.reservations.is_empty());
    assert_eq!(fx.reserved(fx.carton).await, Decimal::ZERO);
    assert_eq!(fx.reserved(fx.bottle).await, Decimal::ZERO);
}

#[sqlx::test(migrations = "./migrations")]
async fn editing_a_formula_from_an_old_copy_is_refused(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let actor = fx.maker.to_string();
    let BomWrite::Done(opened) = fx
        .bom(
            fx.semi,
            ProductionType::Compounding,
            "100",
            "0.95",
            fx.today,
            vec![Fx::phase("A")],
            vec![Fx::line(Some("A"), fx.gly, "30", "0")],
        )
        .await
    else {
        panic!("tạo công thức");
    };
    let id = opened.bom.id;
    let seen = opened.bom.revision;
    let notes = |text: &str| BomPatch {
        notes: Some(Some(text.into())),
        ..Default::default()
    };
    let lines = |qty: &str| BomContent {
        phases: vec![Fx::phase("A")],
        lines: vec![Fx::line(Some("A"), fx.gly, qty, "0")],
        process_doc: None,
    };

    let BomWrite::Done(patched) = fx
        .boms
        .update(id, seen, notes("người thứ nhất"), &actor)
        .await
        .unwrap()
    else {
        panic!("sửa lần đầu");
    };
    assert!(patched.bom.revision > seen);

    assert_eq!(
        fx.boms
            .update(id, seen, notes("người thứ hai"), &actor)
            .await
            .unwrap(),
        BomWrite::Stale
    );
    assert_eq!(
        fx.boms
            .replace_content(id, seen, lines("99"), &actor)
            .await
            .unwrap(),
        BomWrite::Stale
    );

    let BomWrite::Done(replaced) = fx
        .boms
        .replace_content(id, patched.bom.revision, lines("31"), &actor)
        .await
        .unwrap()
    else {
        panic!("lưu nội dung nối tiếp phần đầu");
    };
    assert!(replaced.bom.revision > patched.bom.revision);
    assert_eq!(
        fx.boms
            .replace_content(id, patched.bom.revision, lines("99"), &actor)
            .await
            .unwrap(),
        BomWrite::Stale
    );

    let (a, b) = tokio::join!(
        fx.boms
            .update(id, replaced.bom.revision, notes("a"), &actor),
        fx.boms
            .update(id, replaced.bom.revision, notes("b"), &actor),
    );
    let stale = [a.unwrap(), b.unwrap()]
        .iter()
        .filter(|w| **w == BomWrite::Stale)
        .count();
    assert_eq!(stale, 1);
    let saved = fx.boms.find(id).await.unwrap().unwrap();
    assert_eq!(saved.lines[0].qty, dec("31"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn process_doc_follows_versions_and_orders(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let maker = Fx::actor(fx.maker);
    let BomWrite::Done(draft) = fx
        .bom(
            fx.semi,
            ProductionType::Compounding,
            "100",
            "1",
            fx.today,
            vec![Fx::phase("A")],
            vec![Fx::line(Some("A"), fx.gly, "100", "0")],
        )
        .await
    else {
        panic!("tạo công thức");
    };
    assert_eq!(draft.process_doc, None);
    let id = draft.bom.id;
    let doc = serde_json::json!({"type": "doc", "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "Đun 70 °C, khuấy 15 phút"}]}
    ]});
    let saved = fx
        .boms
        .replace_content(
            id,
            fx.revision(id).await,
            BomContent {
                phases: vec![Fx::phase("A")],
                lines: vec![Fx::line(Some("A"), fx.gly, "100", "0")],
                process_doc: Some(doc.clone()),
            },
            &maker,
        )
        .await
        .unwrap();
    let BomWrite::Done(d) = &saved else {
        panic!("lưu nội dung: {saved:?}");
    };
    assert_eq!(d.process_doc.as_ref(), Some(&doc));
    assert_eq!(
        d.phases.iter().map(|p| p.code.as_str()).collect::<Vec<_>>(),
        ["A"]
    );
    fx.active_bom(saved).await;

    let order = fx.order(fx.semi, "100", "BTP-QT").await;
    let draft_order = fx.orders.find(order).await.unwrap().unwrap();
    assert_eq!(draft_order.process_doc.as_ref(), Some(&doc));
    let OrderWrite::Done(out) = fx
        .orders
        .release(order, fx.maker, vec![], &maker)
        .await
        .unwrap()
    else {
        panic!("phát lệnh");
    };
    assert_eq!(out.detail.process_doc.as_ref(), Some(&doc));
    assert_eq!(out.detail.phases[0].code, "A");

    let BomWrite::Done(v2) = fx
        .boms
        .copy(id, fx.today + Duration::days(10), fx.maker, &maker)
        .await
        .unwrap()
    else {
        panic!("sao chép");
    };
    assert_eq!(v2.process_doc.as_ref(), Some(&doc));
}

#[sqlx::test(migrations = "./migrations")]
async fn production_plan_nets_stock_and_drafts_purchase_orders(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let maker = Fx::actor(fx.maker);
    let plans = PgProductionPlanRepo::new(fx.pool.clone());
    let svl = fx
        .vendor_lot(fx.semi, "VS1", fx.today + Duration::days(200))
        .await;
    fx.opening(&[
        (fx.semi, fx.kg, "SP", "2", "S1", Some(svl), "200000"),
        (fx.gly, fx.kg, "RP", "10", "G1", None, "1000"),
        (fx.bottle, fx.pcs, "PP", "50", "B1", None, "1500"),
    ])
    .await;
    let semi_bom = fx
        .active_bom(
            fx.bom(
                fx.semi,
                ProductionType::Compounding,
                "100",
                "1",
                fx.today,
                vec![Fx::phase("A")],
                vec![
                    Fx::line(Some("A"), fx.gly, "60", "0"),
                    Fx::line(Some("A"), fx.nia, "40", "0"),
                    Fx::line(Some("A"), fx.ro, "10", "0"),
                ],
            )
            .await,
        )
        .await;
    let fg_bom = fx
        .active_bom(
            fx.bom(
                fx.fg,
                ProductionType::Packaging,
                "100",
                "1",
                fx.today,
                vec![],
                vec![
                    Fx::line(None, fx.semi, "5", "0"),
                    Fx::line(None, fx.bottle, "100", "0"),
                    Fx::line(None, fx.carton, "100", "0"),
                ],
            )
            .await,
        )
        .await;
    sqlx::query("UPDATE items SET min_stock_qty_base = 5, reorder_qty_base = 10 WHERE id = $1")
        .bind(fx.gly)
        .execute(&fx.pool)
        .await
        .unwrap();
    let vendor: Uuid =
        sqlx::query_scalar("INSERT INTO vendors (code, name) VALUES ('V1', 'NCC 1') RETURNING id")
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    for item in [fx.gly, fx.bottle] {
        sqlx::query("INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2)")
            .bind(vendor)
            .bind(item)
            .execute(&fx.pool)
            .await
            .unwrap();
    }
    let open_po: Uuid = sqlx::query_scalar(
        "INSERT INTO purchase_orders (po_number, vendor_id, status, order_date, created_by, \
         confirmed_by, confirmed_at) VALUES ('PO-T1', $1, 'CONFIRMED', $2, $3, $3, now()) \
         RETURNING id",
    )
    .bind(vendor)
    .bind(fx.today)
    .bind(fx.maker)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO purchase_order_lines (po_id, line_no, item_id, uom_id, uom_code, uom_name, \
         conversion_factor, ordered_qty, unit_price, vat_rate_pct, received_qty) \
         VALUES ($1, 1, $2, $3, 'KG', 'Kilogram', 1, 4, 52000, 8, 1)",
    )
    .bind(open_po)
    .bind(fx.gly)
    .bind(fx.kg)
    .execute(&fx.pool)
    .await
    .unwrap();

    let line = |bom_id, qty: &str, days| NewPlanLine {
        bom_id,
        qty: dec(qty),
        uom_id: None,
        planned_date: fx.today + Duration::days(days),
        notes: None,
    };
    let input = |lines| PlanInput {
        title: Some("Tháng 1".into()),
        include_incoming: true,
        include_min_stock: true,
        notes: None,
        lines,
    };
    assert_eq!(
        plans
            .create(input(vec![line(fg_bom, "1000", -1)]), fx.maker, &maker)
            .await
            .unwrap(),
        PlanWrite::LinesRejected(vec![(1, PlanLineProblem::BomNotInEffect)])
    );
    assert_eq!(
        plans.create(input(vec![]), fx.maker, &maker).await.unwrap(),
        PlanWrite::NoLines
    );
    let PlanWrite::Done(plan) = plans
        .create(input(vec![line(fg_bom, "1000", 3)]), fx.maker, &maker)
        .await
        .unwrap()
    else {
        panic!("tạo kế hoạch");
    };
    assert!(plan.plan.plan_number.starts_with("PP"));
    assert_eq!(plan.lines[0].qty_base, dec("1000"));
    assert_eq!(plan.lines[0].bom.id, fg_bom);
    let id = plan.plan.id;

    let live = plans.requirements(id).await.unwrap().unwrap();
    assert!(live.live);
    assert_eq!(live.stock_date, Some(fx.today + Duration::days(3)));
    let by_item = |reqs: &domain::entities::production_plan::PlanRequirements, item: Uuid| {
        reqs.materials
            .iter()
            .find(|m| m.item.id == item)
            .cloned()
            .unwrap()
    };
    assert!(live.materials.iter().all(|m| m.item.id != fx.ro));
    let semi = by_item(&live, fx.semi);
    assert_eq!(semi.action, PlanAction::Make);
    assert_eq!(semi.bom.as_ref().map(|b| b.id), Some(semi_bom));
    assert_eq!(semi.required, dec("50"));
    assert_eq!(semi.suggested, dec("48"));
    let gly = by_item(&live, fx.gly);
    assert_eq!(gly.action, PlanAction::Buy);
    assert_eq!(gly.required, dec("28.8"));
    assert_eq!(gly.available, dec("10"));
    assert_eq!(gly.incoming, dec("3"));
    assert_eq!(gly.min_stock, dec("5"));
    assert_eq!(gly.shortage, dec("15.8"));
    assert_eq!(gly.suggested, dec("20.8"));
    assert_eq!(gly.suggested_vendor.as_ref().map(|v| v.id), Some(vendor));
    assert_eq!(gly.unit.as_ref().map(|u| u.code.as_str()), Some("KG"));
    let nia = by_item(&live, fx.nia);
    assert_eq!(nia.suggested, dec("19.2"));
    assert!(nia.vendors.is_empty());
    let bottle = by_item(&live, fx.bottle);
    assert_eq!(bottle.shortage, dec("950"));
    assert_eq!(by_item(&live, fx.carton).suggested, dec("1000"));

    assert_eq!(
        plans
            .create_purchase_orders(id, vec![], fx.maker, &maker)
            .await
            .unwrap(),
        PlanPurchaseWrite::WrongStatus(PlanStatus::Draft)
    );
    let revision = plan.plan.revision;
    let PlanWrite::Done(updated) = plans
        .update(
            id,
            revision,
            PlanInput {
                include_min_stock: false,
                ..input(vec![line(fg_bom, "1000", 3)])
            },
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("sửa kế hoạch");
    };
    assert_eq!(
        plans
            .update(id, revision, input(vec![line(fg_bom, "1", 3)]), &maker)
            .await
            .unwrap(),
        PlanWrite::Stale
    );
    let PlanWrite::Done(_) = plans
        .update(
            id,
            updated.plan.revision,
            input(vec![line(fg_bom, "1000", 3)]),
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("bật lại tồn tối thiểu");
    };
    let revision = plans.find(id).await.unwrap().unwrap().plan.revision;
    let PlanWrite::Done(confirmed) = plans
        .confirm(id, revision, fx.checker, &maker)
        .await
        .unwrap()
    else {
        panic!("chốt kế hoạch");
    };
    assert_eq!(confirmed.plan.status, PlanStatus::Confirmed);
    assert_eq!(
        plans.delete(id, &maker).await.unwrap(),
        PlanWrite::WrongStatus(PlanStatus::Confirmed)
    );

    sqlx::query("UPDATE items SET min_stock_qty_base = 50 WHERE id = $1")
        .bind(fx.gly)
        .execute(&fx.pool)
        .await
        .unwrap();
    let frozen = plans.requirements(id).await.unwrap().unwrap();
    assert!(!frozen.live);
    assert_eq!(by_item(&frozen, fx.gly).suggested, dec("20.8"));

    let PlanPurchaseWrite::Rejected(problems) = plans
        .create_purchase_orders(
            id,
            vec![
                PlanPurchaseLine {
                    item_id: fx.semi,
                    vendor_id: vendor,
                    qty_base: dec("48"),
                },
                PlanPurchaseLine {
                    item_id: fx.carton,
                    vendor_id: vendor,
                    qty_base: dec("1000"),
                },
            ],
            fx.maker,
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("phải chặn");
    };
    assert_eq!(
        problems,
        vec![("SEMI".to_owned(), PlanPurchaseProblem::NotPurchasable)]
    );
    let PlanPurchaseWrite::Rejected(problems) = plans
        .create_purchase_orders(
            id,
            vec![PlanPurchaseLine {
                item_id: fx.carton,
                vendor_id: vendor,
                qty_base: dec("1000"),
            }],
            fx.maker,
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("phải chặn hàng nhà cung cấp không bán");
    };
    assert_eq!(
        problems,
        vec![("BOX".to_owned(), PlanPurchaseProblem::NotSupplied)]
    );

    let PlanPurchaseWrite::Done(created) = plans
        .create_purchase_orders(
            id,
            vec![
                PlanPurchaseLine {
                    item_id: fx.gly,
                    vendor_id: vendor,
                    qty_base: dec("20.8"),
                },
                PlanPurchaseLine {
                    item_id: fx.bottle,
                    vendor_id: vendor,
                    qty_base: dec("950"),
                },
            ],
            fx.maker,
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("tạo đơn mua nháp");
    };
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].line_count, 2);
    let (status, plan_ref, notes): (String, Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT status, production_plan_id, notes FROM purchase_orders WHERE id = $1",
    )
    .bind(created[0].id)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(status, "DRAFT");
    assert_eq!(plan_ref, Some(id));
    assert!(notes.unwrap().contains(&confirmed.plan.plan_number));
    let gly_line: (Decimal, Decimal, Decimal) = sqlx::query_as(
        "SELECT ordered_qty, unit_price, vat_rate_pct FROM purchase_order_lines \
         WHERE po_id = $1 AND item_id = $2",
    )
    .bind(created[0].id)
    .bind(fx.gly)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(gly_line.0, dec("20.8"));
    assert_eq!(gly_line.1.normalize(), dec("52000"));
    assert_eq!(gly_line.2.normalize(), dec("8"));

    let after = plans.requirements(id).await.unwrap().unwrap();
    assert_eq!(by_item(&after, fx.gly).ordered, dec("20.8"));
    assert_eq!(by_item(&after, fx.bottle).ordered, dec("950"));
    let detail = plans.find(id).await.unwrap().unwrap();
    assert_eq!(detail.purchase_orders.len(), 1);
    assert_eq!(detail.plan.purchase_order_count, 1);

    let PlanWrite::Done(cancelled) = plans.cancel(id, fx.checker, &maker).await.unwrap() else {
        panic!("huỷ kế hoạch");
    };
    assert_eq!(cancelled.plan.status, PlanStatus::Cancelled);
}

#[sqlx::test(migrations = "./migrations")]
async fn substitute_material_counts_for_the_formula_line(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let maker = Fx::actor(fx.maker);
    let checker = Fx::actor(fx.checker);
    let keeper = Fx::actor(fx.keeper);
    let alt_vl = fx
        .vendor_lot(fx.semi2, "VALT", fx.today + Duration::days(200))
        .await;
    fx.opening(&[
        (fx.gly, fx.kg, "RP", "100", "G1", None, "1000"),
        (fx.semi2, fx.kg, "SP", "80", "ALT1", Some(alt_vl), "3000"),
        (fx.bottle, fx.pcs, "PP", "50", "B1", None, "10"),
    ])
    .await;
    fx.active_bom(
        fx.bom(
            fx.semi,
            ProductionType::Compounding,
            "100",
            "1",
            fx.today,
            vec![Fx::phase("A")],
            vec![
                Fx::line(Some("A"), fx.ro, "50", "0"),
                Fx::line(Some("A"), fx.gly, "50", "0"),
            ],
        )
        .await,
    )
    .await;
    let order = fx.order(fx.semi, "100", "BTP-TT1").await;
    let OrderWrite::Done(out) = fx
        .orders
        .release(order, fx.maker, vec![], &maker)
        .await
        .unwrap()
    else {
        panic!("phát lệnh");
    };
    let gly = out
        .detail
        .materials
        .iter()
        .find(|m| m.item.code == "GLY")
        .unwrap()
        .id;
    let alt = fx.lot("ALT1").await;
    let swap = |item: Uuid, qty: &str, for_qty: &str| NewIssueLine {
        material_id: Some(gly),
        substitute: Some(NewSubstitute {
            for_qty_base: dec(for_qty),
            reason: "hết hàng".into(),
        }),
        ..Fx::issue_line(item, qty)
    };
    for (line, want) in [
        (
            swap(fx.gly, "1", "1"),
            IssueLineRejection::SubstituteSameItem,
        ),
        (
            swap(fx.semi, "1", "1"),
            IssueLineRejection::SubstituteIsOutput,
        ),
        (
            swap(fx.bottle, "1", "1"),
            IssueLineRejection::SubstituteTypeNotAllowed,
        ),
        (
            NewIssueLine {
                material_id: None,
                ..swap(fx.semi2, "1", "1")
            },
            IssueLineRejection::MaterialRequired,
        ),
        (
            NewIssueLine {
                substitute: None,
                lot_id: Some(alt),
                ..swap(fx.semi2, "1", "1")
            },
            IssueLineRejection::MaterialItemMismatch,
        ),
    ] {
        assert_eq!(
            fx.production_issue(order, vec![line]).await,
            IssueWrite::LinesRejected(vec![(1, want)])
        );
    }

    let IssueWrite::Done(gi) = fx
        .production_issue(
            order,
            vec![
                NewIssueLine {
                    lot_id: Some(alt),
                    ..swap(fx.semi2, "30", "25")
                },
                Fx::issue_line(fx.gly, "10"),
            ],
        )
        .await
    else {
        panic!("tạo phiếu xuất");
    };
    let id = gi.issue.id;
    let (line, own) = (gi.lines[0].id, gi.lines[1].id);
    let s = gi.lines[0].substitute.as_ref().unwrap();
    assert_eq!(
        (s.for_item_code.as_str(), s.for_uom_code.as_str()),
        ("GLY", "KG")
    );
    assert_eq!(s.for_qty_base, dec("25"));
    assert!(s.allowed_by.is_none());
    assert!(gi.lines[1].substitute.is_none());
    let not_substitute = IssueWrite::LinesRejected(vec![(2, IssueLineRejection::NotSubstitute)]);
    assert_eq!(
        fx.issues
            .allow_substitute_line(id, own, fx.checker, &checker)
            .await
            .unwrap(),
        not_substitute
    );
    let patch = |qty: Option<&str>, for_qty: Option<&str>| IssueLinePatch {
        qty: qty.map(dec),
        substitute_for_qty: for_qty.map(dec),
        ..Default::default()
    };
    assert_eq!(
        fx.issues
            .update_line(id, own, patch(None, Some("1")), &keeper)
            .await
            .unwrap(),
        not_substitute
    );

    let allow = async || {
        let IssueWrite::Done(d) = fx
            .issues
            .allow_substitute_line(id, line, fx.checker, &checker)
            .await
            .unwrap()
        else {
            panic!("cho dùng thay thế");
        };
        let s = d.lines[0].substitute.clone().unwrap();
        assert_eq!(s.allowed_by.unwrap().id, fx.checker);
        assert!(s.allowed_at.is_some());
    };
    allow().await;
    let IssueWrite::Done(d) = fx
        .issues
        .update_line(id, line, patch(Some("60"), None), &keeper)
        .await
        .unwrap()
    else {
        panic!("sửa số lượng");
    };
    let s = d.lines[0].substitute.as_ref().unwrap();
    assert_eq!(s.for_qty_base, dec("50"));
    assert!(s.allowed_by.is_none());
    allow().await;
    let IssueWrite::Done(d) = fx
        .issues
        .update_line(id, line, patch(None, Some("40")), &keeper)
        .await
        .unwrap()
    else {
        panic!("sửa lượng thay cho");
    };
    let s = d.lines[0].substitute.as_ref().unwrap();
    assert_eq!(s.for_qty_base, dec("40"));
    assert!(s.allowed_by.is_none());

    for (l, qty) in [(line, "54"), (own, "10")] {
        let IssueWrite::Done(_) = fx
            .issues
            .weigh_line(id, l, fx.maker, None, dec(qty), &maker)
            .await
            .unwrap()
        else {
            panic!("cân");
        };
        let IssueWrite::Done(_) = fx
            .issues
            .verify_line(id, l, fx.checker, &checker)
            .await
            .unwrap()
        else {
            panic!("xác nhận cân");
        };
    }
    assert_eq!(
        fx.issues.post(id, fx.keeper, &keeper).await.unwrap(),
        IssueWrite::LinesRejected(vec![(1, IssueLineRejection::SubstituteNotApproved)])
    );
    allow().await;
    let IssueWrite::Done(_) = fx.issues.post(id, fx.keeper, &keeper).await.unwrap() else {
        panic!("ghi sổ");
    };

    let find = async || {
        let d = fx.orders.find(order).await.unwrap().unwrap();
        d.materials.into_iter().find(|m| m.id == gly).unwrap()
    };
    let m = find().await;
    assert_eq!(m.issued_qty_base, dec("46"));
    assert_eq!(m.remaining_qty_base(), dec("4"));
    assert_eq!(m.substitutes.len(), 1);
    let s = &m.substitutes[0];
    assert_eq!((s.qty_base, s.for_qty_base), (dec("54"), dec("36")));
    assert_eq!(s.lot_code, "ALT1");
    assert_eq!(s.item.code, "SEMI2");
    assert_eq!(s.reason, "hết hàng");
    assert_eq!(s.allowed_by.as_ref().unwrap().id, fx.checker);
    let status = fx.orders.materials_status(order).await.unwrap().unwrap();
    assert_eq!(status.len(), 1);
    assert_eq!(status[0].item.code, "GLY");
    assert_eq!(status[0].issued_qty_base, dec("46"));

    let sp = fx.bin("SP").await;
    let ret = |qty: &str| NewProductionReturn {
        returned_at: None,
        notes: None,
        lines: vec![NewReturnLine {
            material_id: None,
            lot_id: alt,
            storage_bin_id: sp,
            uom_id: None,
            qty: dec(qty),
            notes: None,
        }],
        user_id: fx.keeper,
    };
    let give_back = async |qty: &str| {
        let OrderWrite::Done(d) = fx
            .orders
            .create_return(order, ret(qty), &keeper)
            .await
            .unwrap()
        else {
            panic!("trả vật tư");
        };
        d.returns.last().unwrap().id
    };
    give_back("4").await;
    let m = find().await;
    assert_eq!(m.returned_qty_base, dec("2.666667"));
    assert_eq!(m.net_issued_qty_base(), dec("43.333333"));
    assert_eq!(
        rejected(
            fx.orders
                .create_return(order, ret("51"), &keeper)
                .await
                .unwrap()
        ),
        [OrderProblem::ReturnLine {
            line: 1,
            problem: ReturnLineProblem::ExceedsIssued {
                available: dec("50")
            }
        }]
    );
    assert_eq!(
        rejected(
            fx.orders
                .cancel(order, fx.maker, "bỏ".into(), &maker)
                .await
                .unwrap()
        ),
        [OrderProblem::MaterialsNotReturned(vec![
            ("GLY".into(), dec("10")),
            ("SEMI2".into(), dec("50")),
        ])]
    );
    let rest = give_back("50").await;
    assert_eq!(find().await.net_issued_qty_base(), dec("10"));
    let OrderWrite::Done(_) = fx
        .orders
        .cancel_return(order, rest, fx.keeper, "nhầm".into(), &keeper)
        .await
        .unwrap()
    else {
        panic!("huỷ phiếu trả");
    };
    assert_eq!(find().await.net_issued_qty_base(), dec("43.333333"));

    let st = fx.bin("ST").await;
    let OrderWrite::Done(d) = fx
        .orders
        .complete(
            order,
            CompletionInput {
                produced_qty: dec("100"),
                uom_id: None,
                storage_bin_id: st,
                completed_at: None,
                mfg_date: None,
                expiry_date: None,
                market_lot_code: None,
                package_count: None,
                materials: vec![],
                notes: None,
                user_id: fx.maker,
            },
            &maker,
        )
        .await
        .unwrap()
    else {
        panic!("hoàn thành");
    };
    assert_eq!(d.receipt.unwrap().unit_cost_vnd, dec("1600"));
}

struct Scale {
    fx: Fx,
    weighing: PgWeighingRepo,
    g: Uuid,
    rp: Uuid,
    sp: Uuid,
    g1: Uuid,
    n1: Uuid,
    n2: Uuid,
    s2: Uuid,
}

impl Scale {
    async fn new(pool: PgPool) -> Self {
        let fx = Fx::new(pool.clone()).await;
        let expiry = fx.today + Duration::days(200);
        let v1 = fx.vendor_lot(fx.nia, "VN1", expiry).await;
        let v2 = fx.vendor_lot(fx.nia, "VN2", expiry).await;
        let v3 = fx.vendor_lot(fx.semi2, "VS2", expiry).await;
        fx.opening(&[
            (fx.gly, fx.kg, "RP", "60", "G1", None, "1000"),
            (fx.nia, fx.kg, "RP", "6", "N1", Some(v1), "2000"),
            (fx.nia, fx.kg, "RP", "20", "N2", Some(v2), "2000"),
            (fx.semi2, fx.kg, "SP", "8", "S2", Some(v3), "3000"),
            (fx.bottle, fx.pcs, "PP", "50", "B1", None, "10"),
        ])
        .await;
        fx.active_bom(
            fx.bom(
                fx.semi,
                ProductionType::Compounding,
                "100",
                "1",
                fx.today,
                vec![Fx::phase("A"), Fx::phase("B")],
                vec![
                    Fx::line(Some("A"), fx.ro, "35", "0"),
                    Fx::line(Some("A"), fx.gly, "50", "0"),
                    Fx::line(Some("A"), fx.nia, "10", "0"),
                    Fx::line(Some("B"), fx.semi2, "5", "0"),
                ],
            )
            .await,
        )
        .await;
        Self {
            weighing: PgWeighingRepo::new(pool.clone()),
            g: scalar_id(&pool, "SELECT id FROM uoms WHERE code = $1", "G").await,
            rp: fx.bin("RP").await,
            sp: fx.bin("SP").await,
            g1: fx.lot("G1").await,
            n1: fx.lot("N1").await,
            n2: fx.lot("N2").await,
            s2: fx.lot("S2").await,
            fx,
        }
    }

    async fn released(&self, batch_no: &str) -> Uuid {
        let order = self.fx.order(self.fx.semi, "100", batch_no).await;
        let OrderWrite::Done(_) = self
            .fx
            .orders
            .release(order, self.fx.maker, vec![], &Fx::actor(self.fx.maker))
            .await
            .unwrap()
        else {
            panic!("phát lệnh");
        };
        order
    }

    async fn try_weigh(
        &self,
        order: Uuid,
        user: Uuid,
        lot: Uuid,
        qty: &str,
        uom_id: Option<Uuid>,
    ) -> IssueWrite<WeighingOutcome> {
        let w = NewWeighing {
            lot_id: lot,
            storage_bin_id: if lot == self.s2 { self.sp } else { self.rp },
            uom_id,
            qty: dec(qty),
            material_id: None,
        };
        self.weighing
            .weigh(order, user, w, &Fx::actor(user))
            .await
            .unwrap()
    }

    async fn weigh(&self, order: Uuid, lot: Uuid, qty: &str) -> WeighingOutcome {
        match self.try_weigh(order, self.fx.maker, lot, qty, None).await {
            IssueWrite::Done(o) => o,
            other => panic!("cân: {other:?}"),
        }
    }

    async fn view(&self, order: Uuid) -> WeighingView {
        self.weighing.find(order).await.unwrap().unwrap()
    }

    async fn close(&self, order: Uuid) -> IssueWrite<WeighingView> {
        self.weighing
            .close(order, self.fx.maker, &Fx::actor(self.fx.maker))
            .await
            .unwrap()
    }

    async fn post(&self, issue: Uuid) {
        let detail = self.fx.issues.find(issue).await.unwrap().unwrap();
        for line in detail.lines {
            let IssueWrite::Done(_) = self
                .fx
                .issues
                .verify_line(issue, line.id, self.fx.checker, &Fx::actor(self.fx.checker))
                .await
                .unwrap()
            else {
                panic!("xác nhận cân");
            };
        }
        match self
            .fx
            .issues
            .post(issue, self.fx.keeper, &Fx::actor(self.fx.keeper))
            .await
            .unwrap()
        {
            IssueWrite::Done(_) => {}
            other => panic!("ghi sổ: {other:?}"),
        }
    }

    async fn abort(
        &self,
        order: Uuid,
        lines: Vec<AbortLine>,
    ) -> OrderWrite<domain::entities::production::ProductionOrderDetail> {
        let input = AbortInput {
            user_id: self.fx.maker,
            reason: "cân nhầm công thức".into(),
            lines,
        };
        self.weighing
            .abort(order, input, &Fx::actor(self.fx.maker))
            .await
            .unwrap()
    }

    async fn stock(&self, lot: Uuid) -> (Decimal, Decimal) {
        sqlx::query_as(
            "SELECT COALESCE(sum(qty_base), 0), COALESCE(sum(reserved_qty_base), 0) \
             FROM stock_balances WHERE lot_id = $1",
        )
        .bind(lot)
        .fetch_one(&self.fx.pool)
        .await
        .unwrap()
    }
}

fn taken(view: &WeighingView, code: &str) -> Decimal {
    view.materials
        .iter()
        .find(|m| m.item.code == code)
        .unwrap()
        .taken_qty_base()
}

fn line_of(view: &WeighingView, lot: Uuid) -> &WeighingLine {
    view.lines.iter().find(|l| l.line.lot.id == lot).unwrap()
}

fn give_back(l: &WeighingLine, qty: Option<&str>) -> AbortLine {
    AbortLine {
        issue_line_id: l.line.id,
        return_qty: qty.map_or(l.left_qty(), dec),
        storage_bin_id: Some(l.line.bin.id),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn weighing_in_sessions_holds_stock_and_opens_a_new_slip(pool: PgPool) {
    let s = Scale::new(pool).await;
    let (maker, checker) = (s.fx.maker, s.fx.checker);
    let order = s.released("BTP-C1").await;
    let other = s.released("BTP-C2").await;
    let view = s.view(order).await;
    assert!(view.open_slip.is_none());
    assert!(view.lines.is_empty());
    let phases: Vec<(String, Option<String>, bool)> = view
        .materials
        .iter()
        .map(|m| {
            (
                m.item.code.clone(),
                m.phase_code.clone(),
                m.is_stock_tracked,
            )
        })
        .collect();
    assert_eq!(
        phases,
        [
            ("RO".into(), Some("A".into()), false),
            ("GLY".into(), Some("A".into()), true),
            ("NIA".into(), Some("A".into()), true),
            ("SEMI2".into(), Some("B".into()), true),
        ]
    );

    let Some(ScanTarget::Order(scanned)) = PgPackageRepo::new(s.fx.pool.clone())
        .resolve(&view.order.order_number)
        .await
        .unwrap()
    else {
        panic!("quét mã trên phiếu cân");
    };
    assert_eq!(
        (scanned.id, scanned.batch_no.as_str(), scanned.status),
        (order, "BTP-C1", ProductionOrderStatus::Released)
    );

    let IssueWrite::Done(first) = s.try_weigh(order, maker, s.n1, "4000", Some(s.g)).await else {
        panic!("cân theo gam");
    };
    let slip = first.view.open_slip.clone().unwrap();
    let line = &line_of(&first.view, s.n1).line;
    assert_eq!(line.uom_code, "G");
    assert_eq!((line.qty, line.qty_base), (dec("4000"), dec("4")));
    assert_eq!(line.weighed_by.as_ref().unwrap().id, maker);
    assert_eq!(taken(&first.view, "NIA"), dec("4"));
    assert_eq!(s.stock(s.n1).await, (dec("6"), dec("4")));

    let IssueWrite::Done(second) = s.try_weigh(order, checker, s.n1, "2", None).await else {
        panic!("người khác cân tiếp");
    };
    assert_eq!(second.view.open_slip.as_ref(), Some(&slip));
    assert_eq!(second.view.lines.len(), 2);
    assert_eq!(s.stock(s.n1).await, (dec("6"), dec("6")));
    assert!(matches!(
        s.try_weigh(other, maker, s.n1, "1", None).await,
        IssueWrite::LinesRejected(p)
            if matches!(p[..], [(0, IssueLineRejection::NotEnoughStock { .. })])
    ));
    assert!(s.view(other).await.open_slip.is_none());

    let undo = async |line: Uuid, user: Uuid| {
        s.weighing
            .undo(order, line, user, &Fx::actor(user))
            .await
            .unwrap()
    };
    assert_eq!(
        undo(second.line_id, maker).await,
        IssueWrite::LinesRejected(vec![(0, IssueLineRejection::WeighedByOther)])
    );
    let IssueWrite::Done(view) = undo(second.line_id, checker).await else {
        panic!("bỏ lần cân");
    };
    assert_eq!(taken(&view, "NIA"), dec("4"));
    assert_eq!(s.stock(s.n1).await, (dec("6"), dec("4")));

    let out = s.weigh(order, s.n2, "6").await;
    assert_eq!(taken(&out.view, "NIA"), dec("10"));
    assert_eq!(s.stock(s.g1).await, (dec("60"), dec("60")));
    let out = s.weigh(order, s.g1, "50").await;
    assert_eq!(taken(&out.view, "GLY"), dec("50"));
    assert_eq!(s.stock(s.g1).await, (dec("60"), dec("60")));

    let b1 = s.fx.lot("B1").await;
    assert!(matches!(
        s.try_weigh(order, maker, b1, "1", None).await,
        IssueWrite::LinesRejected(_)
    ));
    assert_eq!(
        s.fx.issues
            .delete(slip.id, &Fx::actor(s.fx.keeper))
            .await
            .unwrap(),
        IssueWrite::HasWeighedLines
    );
    let held =
        s.fx.orders
            .find(order)
            .await
            .unwrap()
            .unwrap()
            .reservations
            .into_iter()
            .find(|r| r.lot.id == s.n2)
            .unwrap();
    assert_eq!((held.qty_base, held.weighed_qty_base), (dec("6"), dec("6")));
    assert_eq!(
        rejected(
            s.fx.orders
                .unreserve(order, held.id, &Fx::actor(maker))
                .await
                .unwrap()
        ),
        [OrderProblem::ReservationWeighed]
    );

    let IssueWrite::Done(view) = s.close(order).await else {
        panic!("kết thúc đợt cân");
    };
    assert!(view.open_slip.is_none());
    assert_eq!(s.close(order).await, IssueWrite::NoOpenWeighing);
    let closed = s.fx.issues.find(slip.id).await.unwrap().unwrap();
    assert!(closed.issue.weighing_closed_at.is_some());

    let next = s.weigh(order, s.s2, "3").await;
    let slip2 = next.view.open_slip.clone().unwrap();
    assert_ne!(slip2.id, slip.id);
    assert_eq!(s.stock(s.s2).await, (dec("8"), dec("3")));

    s.post(slip.id).await;
    assert_eq!(s.stock(s.n1).await, (dec("2"), dec("0")));
    assert_eq!(s.stock(s.n2).await, (dec("14"), dec("0")));
    assert_eq!(s.stock(s.g1).await, (dec("10"), dec("10")));
    let view = s.view(order).await;
    assert_eq!(taken(&view, "NIA"), dec("10"));
    assert_eq!(taken(&view, "SEMI2"), dec("3"));
    assert_eq!(line_of(&view, s.n1).left_qty_base, dec("4"));

    let IssueWrite::Done(d) =
        s.fx.issues
            .cancel(
                slip2.id,
                s.fx.keeper,
                "cân nhầm".into(),
                &Fx::actor(s.fx.keeper),
            )
            .await
            .unwrap()
    else {
        panic!("huỷ phiếu đã cân chưa ghi sổ");
    };
    assert_eq!(d.issue.status, StockDocStatus::Cancelled);
    assert_eq!(s.stock(s.s2).await, (dec("8"), dec("0")));
    let view = s.view(order).await;
    let kept = line_of(&view, s.s2);
    assert_eq!(kept.issue_status, StockDocStatus::Cancelled);
    assert_eq!(kept.left_qty_base, Decimal::ZERO);
    assert_eq!(kept.line.weighed_by.as_ref().unwrap().id, maker);
    assert_eq!(taken(&view, "SEMI2"), Decimal::ZERO);
}

#[sqlx::test(migrations = "./migrations")]
async fn weighing_fills_prepared_lines_and_drops_leftovers(pool: PgPool) {
    let s = Scale::new(pool).await;
    let order = s.released("BTP-C3").await;
    let prepared = |lot: Uuid, qty: &str| NewIssueLine {
        lot_id: Some(lot),
        storage_bin_id: Some(s.rp),
        ..Fx::issue_line(s.fx.nia, qty)
    };
    let IssueWrite::Done(gi) =
        s.fx.production_issue(order, vec![prepared(s.n1, "6"), prepared(s.n2, "4")])
            .await
    else {
        panic!("tạo phiếu xuất");
    };
    let (first, second) = (gi.lines[0].id, gi.lines[1].id);
    let view = s.view(order).await;
    assert_eq!(view.open_slip.unwrap().id, gi.issue.id);
    assert_eq!(s.stock(s.n1).await.1, Decimal::ZERO);

    let keeper = Fx::actor(s.fx.keeper);
    let IssueWrite::Done(d) =
        s.fx.issues
            .weigh_line(
                gi.issue.id,
                first,
                s.fx.maker,
                Some(s.g),
                dec("500"),
                &keeper,
            )
            .await
            .unwrap()
    else {
        panic!("cân theo gam trên phiếu");
    };
    let line = d.lines.iter().find(|l| l.id == first).unwrap();
    assert_eq!((line.qty_base, line.planned_qty), (dec("0.5"), dec("6000")));
    assert_eq!(s.stock(s.n1).await.1, dec("0.5"));
    let patch = IssueLinePatch {
        qty: Some(dec("600")),
        ..Default::default()
    };
    let IssueWrite::Done(d) =
        s.fx.issues
            .update_line(gi.issue.id, first, patch, &keeper)
            .await
            .unwrap()
    else {
        panic!("sửa dòng đã cân");
    };
    assert!(
        d.lines
            .iter()
            .find(|l| l.id == first)
            .unwrap()
            .weighed_by
            .is_none()
    );
    assert_eq!(s.stock(s.n1).await.1, Decimal::ZERO);

    let out = s.weigh(order, s.n2, "10.2").await;
    assert_eq!(out.line_id, second);
    assert_eq!(out.dropped_lines, 1);
    assert_eq!(out.view.lines.len(), 1);
    assert_eq!(taken(&out.view, "NIA"), dec("10.2"));
    assert_eq!(s.stock(s.n2).await, (dec("20"), dec("10.2")));

    s.fx.active_bom(
        s.fx.bom(
            s.fx.fg,
            ProductionType::Packaging,
            "1",
            "1",
            s.fx.today,
            vec![],
            vec![
                Fx::line(None, s.fx.semi, "0.03", "0"),
                Fx::line(None, s.fx.bottle, "1", "0"),
            ],
        )
        .await,
    )
    .await;
    let packing = s.fx.order(s.fx.fg, "10", "TP-C3").await;
    let OrderWrite::Done(_) =
        s.fx.orders
            .release(packing, s.fx.maker, vec![], &Fx::actor(s.fx.maker))
            .await
            .unwrap()
    else {
        panic!("phát lệnh đóng gói");
    };
    assert_eq!(
        s.try_weigh(packing, s.fx.maker, s.n2, "1", None).await,
        IssueWrite::LinesRejected(vec![(0, IssueLineRejection::PackagingNotWeighed)])
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn aborting_a_batch_returns_stock_and_records_losses(pool: PgPool) {
    let s = Scale::new(pool).await;
    let order = s.released("BTP-C4").await;
    s.weigh(order, s.n1, "6").await;
    s.weigh(order, s.n2, "4").await;
    let out = s.weigh(order, s.g1, "50").await;
    let slip = out.view.open_slip.unwrap();
    let IssueWrite::Done(_) = s.close(order).await else {
        panic!("kết thúc đợt cân");
    };
    s.post(slip.id).await;
    let OrderWrite::Done(_) =
        s.fx.orders
            .create_return(
                order,
                NewProductionReturn {
                    returned_at: None,
                    notes: None,
                    lines: vec![NewReturnLine {
                        material_id: None,
                        lot_id: s.n1,
                        storage_bin_id: s.rp,
                        uom_id: None,
                        qty: dec("1"),
                        notes: None,
                    }],
                    user_id: s.fx.keeper,
                },
                &Fx::actor(s.fx.keeper),
            )
            .await
            .unwrap()
    else {
        panic!("trả vật tư");
    };
    let slip2 = s.weigh(order, s.s2, "3").await.view.open_slip.unwrap();

    let view = s.view(order).await;
    let (n1, n2, g1, s2) = (
        line_of(&view, s.n1),
        line_of(&view, s.n2),
        line_of(&view, s.g1),
        line_of(&view, s.s2),
    );
    assert_eq!(n1.left_qty(), dec("5"));
    assert_eq!(
        rejected(s.abort(order, vec![give_back(n1, None)]).await),
        [OrderProblem::AbortLinesChanged]
    );
    assert_eq!(
        rejected(
            s.abort(
                order,
                vec![
                    give_back(n1, Some("6")),
                    give_back(n2, None),
                    give_back(g1, None),
                    give_back(s2, None),
                ]
            )
            .await
        ),
        [OrderProblem::AbortReturnTooMuch {
            line: 1,
            available: dec("5")
        }]
    );
    let OrderWrite::Done(d) = s
        .abort(
            order,
            vec![
                give_back(n1, None),
                give_back(n2, Some("1")),
                give_back(g1, None),
                give_back(s2, None),
            ],
        )
        .await
    else {
        panic!("huỷ mẻ");
    };
    assert_eq!(d.order.status, ProductionOrderStatus::Cancelled);
    assert_eq!(d.losses.len(), 1);
    assert_eq!(
        (d.losses[0].lot_code.as_str(), d.losses[0].qty_base),
        ("N2", dec("3"))
    );
    assert_eq!(s.stock(s.n1).await, (dec("6"), dec("0")));
    assert_eq!(s.stock(s.n2).await, (dec("17"), dec("0")));
    assert_eq!(s.stock(s.g1).await, (dec("60"), dec("0")));
    assert_eq!(s.stock(s.s2).await, (dec("8"), dec("0")));
    let gi = s.fx.issues.find(slip2.id).await.unwrap().unwrap();
    assert_eq!(gi.issue.status, StockDocStatus::Cancelled);
    assert_eq!(s.view(order).await.lines.len(), 4);
}

#[sqlx::test(migrations = "./migrations")]
async fn aborting_an_unposted_slip_books_only_what_was_lost(pool: PgPool) {
    let s = Scale::new(pool).await;
    let order = s.released("BTP-C5").await;
    s.weigh(order, s.n2, "4").await;
    let out = s.weigh(order, s.g1, "20").await;
    let slip = out.view.open_slip.clone().unwrap();
    let OrderWrite::Done(d) = s
        .abort(
            order,
            vec![
                give_back(line_of(&out.view, s.n2), Some("1.5")),
                give_back(line_of(&out.view, s.g1), None),
            ],
        )
        .await
    else {
        panic!("huỷ mẻ");
    };
    assert_eq!(d.losses[0].qty_base, dec("2.5"));
    assert_eq!(s.stock(s.n2).await, (dec("17.5"), dec("0")));
    assert_eq!(s.stock(s.g1).await, (dec("60"), dec("0")));
    let gi = s.fx.issues.find(slip.id).await.unwrap().unwrap();
    assert_eq!(gi.issue.status, StockDocStatus::Posted);

    let empty = s.released("BTP-C6").await;
    let OrderWrite::Done(d) = s.abort(empty, vec![]).await else {
        panic!("huỷ mẻ chưa cân");
    };
    assert_eq!(d.order.status, ProductionOrderStatus::Cancelled);
    assert!(d.losses.is_empty());
}
