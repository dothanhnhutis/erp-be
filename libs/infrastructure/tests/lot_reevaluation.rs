//! Đánh giá lại lô: worker chuyển lô tới hạn dùng sang chờ kiểm nghiệm lại; QC chốt kết quả kèm
//! file bằng chứng — đạt thì duyệt lại + gia hạn HSD (lô mua về có HSD riêng, lô cùng lô NCC
//! không chọn vẫn hết hạn), không đạt thì loại; hồ sơ chỉ ghi thêm.
//! Chạy: cargo test -p infrastructure --test lot_reevaluation  (cần DATABASE_URL)

use chrono::{Duration, NaiveDate, Utc};
use domain::{
    entities::{
        notification::{NotificationEntity, NotificationType},
        scheduled_job::vn_date,
        stock::{LotDetail, LotStatus, QcAction, ReevaluationMethod, ReevaluationResult},
        stock_issue::IssueType,
        stock_opening::StockOpeningDetail,
    },
    repositories::{
        notification::{NotificationDispatchRepo, NotificationFacts},
        scheduled_job::ScheduledJobRepo,
        stock::{
            LotQcWrite, LotReevaluationRepo, LotRepo, LotWrite, NewCoaFile, NewReevaluation,
            ReevaluationWrite,
        },
        stock_issue::{IssueWrite, NewIssueLine, NewStockIssue, StockIssueRepo},
        stock_opening::{NewOpeningLine, NewStockOpening, OpeningWrite, StockOpeningRepo},
    },
};
use infrastructure::{
    repositories::{
        notification::PgNotificationRepo,
        scheduled_job::PgScheduledJobRepo,
        stock::{issue::PgStockIssueRepo, lot::PgLotRepo, opening::PgStockOpeningRepo},
    },
    seed::system::sync_system,
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

struct Fx {
    pool: PgPool,
    lots: PgLotRepo,
    user: Uuid,
    actor: String,
    qc: Uuid,
    kg: Uuid,
    eth: Uuid,
    a01: Uuid,
    vendor_lot: Uuid,
    today: NaiveDate,
}

async fn scalar(pool: &PgPool, sql: &'static str) -> Uuid {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user = scalar(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('kho@test.vn', 'kho', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let qc = scalar(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('qc@test.vn', 'qc', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let kg = scalar(&pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let eth: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc) \
             VALUES ('ETH', 'Ethanol', 'RAW_MATERIAL', $1, FALSE, TRUE) RETURNING id",
        )
        .bind(kg)
        .fetch_one(&pool)
        .await
        .unwrap();
        let loc = scalar(
            &pool,
            "INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id",
        )
        .await;
        let zone: Uuid = sqlx::query_scalar(
            "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
             VALUES ($1, 'NL', 'NL', 'RAW_MATERIAL') RETURNING id",
        )
        .bind(loc)
        .fetch_one(&pool)
        .await
        .unwrap();
        let a01: Uuid = sqlx::query_scalar(
            "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
             VALUES ($1, 'A01', 'A01', 'PRESERVATION') RETURNING id",
        )
        .bind(zone)
        .fetch_one(&pool)
        .await
        .unwrap();
        // Hạn còn xa lúc nhập; test kéo hạn về quá khứ sau.
        let vendor_lot: Uuid = sqlx::query_scalar(
            "INSERT INTO vendor_lots (item_id, vendor_lot_code, expiry_date, \
             expiry_date_precision) VALUES ($1, 'NCC-01', '2030-01-01', 'DAY') RETURNING id",
        )
        .bind(eth)
        .fetch_one(&pool)
        .await
        .unwrap();
        Self {
            lots: PgLotRepo::new(pool.clone()),
            pool,
            user,
            actor: user.to_string(),
            qc,
            kg,
            eth,
            a01,
            vendor_lot,
            today: vn_date(Utc::now()),
        }
    }

    /// Tồn đầu kỳ ETH đã duyệt ở A01: (mã lô, có gắn lô NCC NCC-01) → id lô theo thứ tự.
    async fn released_lots(&self, lots: &[(&str, bool)]) -> Vec<Uuid> {
        let repo = PgStockOpeningRepo::new(self.pool.clone());
        let lines = lots
            .iter()
            .map(|(code, with_vendor_lot)| NewOpeningLine {
                item_id: self.eth,
                storage_bin_id: self.a01,
                uom_id: self.kg,
                qty: dec("10"),
                lot_code: Some((*code).to_owned()),
                vendor_lot_id: with_vendor_lot.then_some(self.vendor_lot),
                lot_status: LotStatus::Released,
                unit_cost_vnd: dec("25000"),
                package_count: None,
                notes: None,
            })
            .collect();
        let OpeningWrite::Done(draft) = repo
            .create(
                NewStockOpening {
                    opening_date: NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
                    notes: None,
                    created_by: self.user,
                    lines,
                },
                &self.actor,
            )
            .await
            .unwrap()
        else {
            panic!("tạo phiếu tồn đầu");
        };
        let OpeningWrite::Done(posted): OpeningWrite<StockOpeningDetail> = repo
            .post(draft.opening.id, self.user, &self.actor)
            .await
            .unwrap()
        else {
            panic!("ghi sổ tồn đầu");
        };
        posted
            .lines
            .iter()
            .map(|l| l.lot.as_ref().unwrap().id)
            .collect()
    }

    async fn set_vendor_expiry(&self, date: NaiveDate) {
        sqlx::query("UPDATE vendor_lots SET expiry_date = $2 WHERE id = $1")
            .bind(self.vendor_lot)
            .bind(date)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn set_own_expiry(&self, lot: Uuid, date: NaiveDate) {
        sqlx::query("UPDATE lots SET expiry_date = $2 WHERE id = $1")
            .bind(lot)
            .bind(date)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn detail(&self, lot: Uuid) -> LotDetail {
        self.lots.find(lot).await.unwrap().unwrap()
    }

    fn input(&self, lot_ids: Vec<Uuid>, method: ReevaluationMethod) -> NewReevaluation {
        NewReevaluation {
            lot_ids,
            method,
            lab_name: None,
            report_no: Some("COA-2026-99".into()),
            tested_on: self.today,
            result: ReevaluationResult::Pass,
            new_expiry_date: Some(self.today + Duration::days(180)),
            new_retest_date: Some(self.today + Duration::days(90)),
            notes: None,
        }
    }

    fn file(&self) -> NewCoaFile {
        let file_id = Uuid::now_v7();
        NewCoaFile {
            file_id,
            destination: "lots/x/reevaluations".into(),
            file_name: format!("{file_id}.pdf"),
            original_name: "coa-moi.pdf".into(),
            mime_type: "application/pdf",
            size: 1234,
        }
    }

    async fn reevaluate(&self, input: NewReevaluation) -> ReevaluationWrite<LotStatus> {
        match self
            .lots
            .reevaluate(input, self.file(), self.qc)
            .await
            .unwrap()
        {
            ReevaluationWrite::Done(d) => ReevaluationWrite::Done(d.lot.status),
            ReevaluationWrite::NotFound => ReevaluationWrite::NotFound,
            ReevaluationWrite::OtherLotNotFound(id) => ReevaluationWrite::OtherLotNotFound(id),
            ReevaluationWrite::WrongStatus { lot_code, status } => {
                ReevaluationWrite::WrongStatus { lot_code, status }
            }
            ReevaluationWrite::NoVendorLot { lot_code } => {
                ReevaluationWrite::NoVendorLot { lot_code }
            }
            ReevaluationWrite::NotSameVendorLot { lot_code } => {
                ReevaluationWrite::NotSameVendorLot { lot_code }
            }
            ReevaluationWrite::ExpiryRequired { lot_code, expiry } => {
                ReevaluationWrite::ExpiryRequired { lot_code, expiry }
            }
            ReevaluationWrite::ExpiryNotExtended { lot_code, expiry } => {
                ReevaluationWrite::ExpiryNotExtended { lot_code, expiry }
            }
            ReevaluationWrite::RetestNotBeforeExpiry { lot_code, expiry } => {
                ReevaluationWrite::RetestNotBeforeExpiry { lot_code, expiry }
            }
            ReevaluationWrite::VendorLotMissing { lot_code } => {
                ReevaluationWrite::VendorLotMissing { lot_code }
            }
            ReevaluationWrite::CoaMissing { lot_code } => {
                ReevaluationWrite::CoaMissing { lot_code }
            }
        }
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    async fn sell(&self, lot: Uuid) -> bool {
        let issues = PgStockIssueRepo::new(self.pool.clone());
        let outcome = issues
            .create(
                NewStockIssue {
                    issue_type: IssueType::Sale,
                    production_order_id: None,
                    vendor_id: None,
                    counterparty: Some("Khách lẻ".into()),
                    issued_at: None,
                    reason: None,
                    notes: None,
                    created_by: self.user,
                    lines: vec![NewIssueLine {
                        item_id: self.eth,
                        lot_id: Some(lot),
                        storage_bin_id: None,
                        location_id: None,
                        uom_id: None,
                        qty: dec("1"),
                        material_id: None,
                        notes: None,
                    }],
                },
                &self.actor,
            )
            .await
            .unwrap();
        matches!(outcome, IssueWrite::Done(_))
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_lots_move_to_retest_with_the_reason(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let [bought, own, fresh] = fx
        .released_lots(&[("L-MUA", true), ("L-SX", false), ("L-CON", false)])
        .await[..]
    else {
        panic!("3 lô");
    };
    let expired_on = fx.today - Duration::days(2);
    fx.set_vendor_expiry(expired_on).await;
    fx.set_own_expiry(own, fx.today).await;
    fx.set_own_expiry(fresh, fx.today + Duration::days(1)).await;

    let jobs = PgScheduledJobRepo::new(fx.pool.clone());
    assert_eq!(jobs.start_due_retests(fx.today).await.unwrap(), Some(2));
    assert_eq!(fx.detail(bought).await.lot.status, LotStatus::Retest);
    assert_eq!(fx.detail(own).await.lot.status, LotStatus::Retest);
    assert_eq!(fx.detail(fresh).await.lot.status, LotStatus::Released);

    let detail = fx.detail(bought).await;
    let note = format!("Tới hạn dùng {}", expired_on.format("%d/%m/%Y"));
    assert_eq!(detail.lot.qc_notes.as_deref(), Some(note.as_str()));
    let last = detail.qc_events.last().unwrap();
    assert_eq!(last.notes.as_deref(), Some(note.as_str()));
    assert!(last.created_by.is_none());

    // Thông báo gộp: lô hết hạn, ngày tới hạn = hạn dùng.
    let job: Uuid = sqlx::query_scalar(
        "SELECT (payload->>'entity_id')::UUID FROM outbox_events \
         WHERE topic = 'notification.create' AND payload->>'type' = 'LOT_RETEST_DUE'",
    )
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    let Some(NotificationFacts::LotRetestDue { lots }) = PgNotificationRepo::new(fx.pool.clone())
        .facts(
            NotificationType::LotRetestDue,
            NotificationEntity::StockAlert,
            job,
        )
        .await
        .unwrap()
    else {
        panic!("cần dữ kiện lô chờ kiểm lại");
    };
    let listed: Vec<(&str, NaiveDate, bool)> = lots
        .iter()
        .map(|l| (l.lot_code.as_str(), l.due_date, l.expired))
        .collect();
    assert_eq!(
        listed,
        [("L-MUA", expired_on, true), ("L-SX", fx.today, true)]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn passing_extends_only_the_chosen_lots_of_a_vendor_lot(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let [a, b, c] = fx
        .released_lots(&[("L-A", true), ("L-B", true), ("L-C", true)])
        .await[..]
    else {
        panic!("3 lô");
    };
    let old_expiry = fx.today - Duration::days(1);
    fx.set_vendor_expiry(old_expiry).await;
    let jobs = PgScheduledJobRepo::new(fx.pool.clone());
    assert_eq!(jobs.start_due_retests(fx.today).await.unwrap(), Some(3));

    let input = fx.input(vec![a, b], ReevaluationMethod::VendorCoa);
    let new_expiry = input.new_expiry_date.unwrap();
    let new_retest = input.new_retest_date;
    assert_eq!(
        fx.reevaluate(input).await,
        ReevaluationWrite::Done(LotStatus::Released)
    );

    for lot in [a, b] {
        let d = fx.detail(lot).await;
        assert_eq!(d.lot.status, LotStatus::Released);
        assert!(d.lot.expiry_extended);
        assert!(!d.lot.is_expired);
        assert_eq!(d.lot.expiry.unwrap().date(), new_expiry);
        assert_eq!(d.lot.retest_date, new_retest);
        assert_eq!(d.lot.released_by.as_ref().unwrap().id, fx.qc);
        // HSD gốc của NCC giữ nguyên.
        assert_eq!(
            d.lot.vendor_lot.as_ref().unwrap().expiry.unwrap().date(),
            old_expiry
        );
        let [r] = &d.reevaluations[..] else {
            panic!("1 lần đánh giá lại");
        };
        assert_eq!(r.method, ReevaluationMethod::VendorCoa);
        assert_eq!(r.result, ReevaluationResult::Pass);
        assert_eq!(r.old_expiry_date, Some(old_expiry));
        assert_eq!(r.new_expiry_date, Some(new_expiry));
        assert_eq!(r.file.original_name, "coa-moi.pdf");
        assert_eq!(r.created_by.id, fx.qc);
        let last = d.qc_events.last().unwrap();
        assert_eq!(
            (last.from_status, last.to_status),
            (Some(LotStatus::Retest), LotStatus::Released)
        );
        assert!(
            last.notes
                .as_deref()
                .unwrap()
                .starts_with("Đánh giá lại đạt — COA / thư gia hạn của NCC, số COA-2026-99"),
            "{:?}",
            last.notes
        );
    }
    // Một file dùng chung cho 2 lô; lô không chọn vẫn hết hạn, vẫn chờ.
    assert_eq!(fx.count("SELECT count(*) FROM lot_reevaluations").await, 2);
    assert_eq!(
        fx.count("SELECT count(DISTINCT file_id) FROM lot_reevaluations")
            .await,
        1
    );
    let other = fx.detail(c).await;
    assert_eq!(other.lot.status, LotStatus::Retest);
    assert!(other.lot.is_expired);
    assert!(!other.lot.expiry_extended);

    // Lô đã gia hạn xuất bán được; lô chưa thì không.
    assert!(fx.sell(a).await);
    assert!(!fx.sell(c).await);

    // Hết hạn theo lô NCC nhưng đã gia hạn: tạm giữ rồi duyệt thường vẫn được.
    let qc = |action| {
        fx.lots
            .change_status(a, action, fx.qc, Some("Khiếu nại".into()), None, &fx.actor)
    };
    assert!(matches!(
        qc(QcAction::Hold).await.unwrap(),
        LotQcWrite::Done(_)
    ));
    assert!(matches!(
        qc(QcAction::Release).await.unwrap(),
        LotQcWrite::Done(_)
    ));
    // Không đổi / gỡ lô NCC của lô đã gia hạn (kể cả khi về chờ QC).
    assert!(matches!(
        qc(QcAction::Hold).await.unwrap(),
        LotQcWrite::Done(_)
    ));
    assert_eq!(
        fx.lots.set_vendor_lot(a, None, &fx.actor).await.unwrap(),
        LotWrite::ExpiryExtended
    );

    // Lô chưa gia hạn: duyệt thường vẫn bị chặn vì hết hạn.
    assert!(matches!(
        fx.lots
            .change_status(c, QcAction::Release, fx.qc, None, None, &fx.actor)
            .await
            .unwrap(),
        LotQcWrite::Expired(_)
    ));

    // Tải file: chỉ theo đúng lô.
    let id = fx.detail(b).await.reevaluations[0].id;
    assert!(fx.lots.find_reevaluation(b, id).await.unwrap().is_some());
    assert!(fx.lots.find_reevaluation(c, id).await.unwrap().is_none());
}

#[sqlx::test(migrations = "./migrations")]
async fn rules_are_checked_before_anything_is_written(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let [bought, other_bought, own, fresh] = fx
        .released_lots(&[
            ("L-MUA", true),
            ("L-MUA2", true),
            ("L-SX", false),
            ("L-CON", false),
        ])
        .await[..]
    else {
        panic!("4 lô");
    };
    let old_expiry = fx.today - Duration::days(1);
    fx.set_vendor_expiry(old_expiry).await;
    fx.set_own_expiry(own, old_expiry).await;
    PgScheduledJobRepo::new(fx.pool.clone())
        .start_due_retests(fx.today)
        .await
        .unwrap();

    // Lô đã duyệt, còn hạn: không đánh giá lại.
    assert_eq!(
        fx.reevaluate(fx.input(vec![fresh], ReevaluationMethod::InHouse))
            .await,
        ReevaluationWrite::WrongStatus {
            lot_code: "L-CON".into(),
            status: LotStatus::Released
        }
    );
    // Đạt mà không gia hạn lô đã hết hạn.
    let mut keep = fx.input(vec![bought], ReevaluationMethod::InHouse);
    keep.new_expiry_date = None;
    keep.new_retest_date = None;
    assert!(matches!(
        fx.reevaluate(keep).await,
        ReevaluationWrite::ExpiryRequired { lot_code, .. } if lot_code == "L-MUA"
    ));
    // HSD mới không sau HSD cũ.
    let mut shorter = fx.input(vec![bought], ReevaluationMethod::InHouse);
    shorter.new_expiry_date = Some(old_expiry);
    shorter.new_retest_date = None;
    assert!(matches!(
        fx.reevaluate(shorter).await,
        ReevaluationWrite::ExpiryNotExtended { .. }
    ));
    // COA NCC cho lô không có lô NCC.
    assert_eq!(
        fx.reevaluate(fx.input(vec![own], ReevaluationMethod::VendorCoa))
            .await,
        ReevaluationWrite::NoVendorLot {
            lot_code: "L-SX".into()
        }
    );
    // Áp chung lô khác lô NCC → huỷ cả lần (lô hợp lệ đứng trước cũng không được ghi).
    assert_eq!(
        fx.reevaluate(fx.input(
            vec![bought, other_bought, own],
            ReevaluationMethod::VendorCoa
        ))
        .await,
        ReevaluationWrite::NotSameVendorLot {
            lot_code: "L-SX".into()
        }
    );
    let ghost = Uuid::now_v7();
    assert_eq!(
        fx.reevaluate(fx.input(vec![bought, ghost], ReevaluationMethod::VendorCoa))
            .await,
        ReevaluationWrite::OtherLotNotFound(ghost)
    );
    assert_eq!(
        fx.reevaluate(fx.input(vec![ghost], ReevaluationMethod::InHouse))
            .await,
        ReevaluationWrite::NotFound
    );
    assert_eq!(fx.count("SELECT count(*) FROM lot_reevaluations").await, 0);
    assert_eq!(fx.count("SELECT count(*) FROM files").await, 0);
    assert_eq!(fx.detail(bought).await.lot.status, LotStatus::Retest);

    // Không đạt (gửi kiểm nghiệm) → loại lô.
    let mut fail = fx.input(vec![own], ReevaluationMethod::ExternalLab);
    fail.lab_name = Some("Viện Kiểm nghiệm".into());
    fail.result = ReevaluationResult::Fail;
    fail.new_expiry_date = None;
    fail.new_retest_date = None;
    fail.notes = Some("Vi sinh vượt giới hạn".into());
    assert_eq!(
        fx.reevaluate(fail).await,
        ReevaluationWrite::Done(LotStatus::Rejected)
    );
    let d = fx.detail(own).await;
    assert_eq!(d.lot.rejected_by.as_ref().unwrap().id, fx.qc);
    assert!(!d.lot.expiry_extended);
    assert_eq!(d.reevaluations[0].result, ReevaluationResult::Fail);
    assert_eq!(
        d.reevaluations[0].lab_name.as_deref(),
        Some("Viện Kiểm nghiệm")
    );

    // Hồ sơ chỉ ghi thêm.
    for sql in [
        "UPDATE lot_reevaluations SET notes = 'sửa'",
        "DELETE FROM lot_reevaluations",
    ] {
        let err = sqlx::query(sql).execute(&fx.pool).await.unwrap_err();
        assert!(
            err.to_string().contains("chỉ được ghi thêm"),
            "{sql}: {err}"
        );
    }
}
