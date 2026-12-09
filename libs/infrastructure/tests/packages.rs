//! Thùng + nhãn: tạo thùng khi ghi sổ tồn đầu kỳ (STT nối tiếp trong lô, chia lượng), huỷ phiếu
//! → thùng VOID, chia lại trước lần in đầu, quét mã, in nhãn (lần đầu / in lại cần lý do, nhãn
//! trạng thái QC theo trạng thái, nhãn vị trí), in đồng thời.
//! Chạy: cargo test -p infrastructure --test packages  (cần DATABASE_URL)

use chrono::NaiveDate;
use domain::{
    entities::{
        package::{LabelData, LabelKind, PackageStatus, PrintedLabel, ScanTarget},
        stock::{LotStatus, QcAction},
        stock_opening::StockOpeningDetail,
    },
    repositories::{
        package::{LabelWrite, PackagePlan, PackageRepo, PackageWrite},
        stock::LotRepo,
        stock_opening::{
            NewOpeningLine, NewStockOpening, OpeningLineRejection, OpeningWrite, StockOpeningRepo,
        },
    },
};
use infrastructure::{
    repositories::stock::{lot::PgLotRepo, opening::PgStockOpeningRepo, package::PgPackageRepo},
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
    openings: PgStockOpeningRepo,
    packages: PgPackageRepo,
    user: Uuid,
    actor: String,
    kg: Uuid,
    g: Uuid,
    gly: Uuid,
    tt: Uuid,
    a01: Uuid,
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
        let kg = scalar(&pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let g = scalar(&pool, "SELECT id FROM uoms WHERE code = 'G'").await;
        let gly: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id) \
             VALUES ('GLY', 'Glycerin', 'RAW_MATERIAL', $1) RETURNING id",
        )
        .bind(kg)
        .fetch_one(&pool)
        .await
        .unwrap();
        let k1 = scalar(
            &pool,
            "INSERT INTO locations (code, name) VALUES ('K1', 'Kho 1') RETURNING id",
        )
        .await;
        let zone: Uuid = sqlx::query_scalar(
            "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
             VALUES ($1, 'NL', 'Nguyên liệu', 'RAW_MATERIAL') RETURNING id",
        )
        .bind(k1)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut bins = Vec::new();
        for (code, bin_type) in [("TT", "TEMPORARY"), ("A01", "PRESERVATION")] {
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
        Self {
            openings: PgStockOpeningRepo::new(pool.clone()),
            packages: PgPackageRepo::new(pool.clone()),
            pool,
            user,
            actor: user.to_string(),
            kg,
            g,
            gly,
            tt: bins[0],
            a01: bins[1],
        }
    }

    fn line(
        &self,
        bin: Uuid,
        qty: &str,
        code: Option<&str>,
        packages: Option<i32>,
    ) -> NewOpeningLine {
        NewOpeningLine {
            item_id: self.gly,
            storage_bin_id: bin,
            uom_id: self.kg,
            qty: dec(qty),
            lot_code: code.map(str::to_owned),
            vendor_lot_id: None,
            lot_status: LotStatus::Released,
            unit_cost_vnd: dec("25000"),
            package_count: packages,
            notes: None,
        }
    }

    async fn post(&self, lines: Vec<NewOpeningLine>) -> OpeningWrite<StockOpeningDetail> {
        let draft = match self
            .openings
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
        {
            OpeningWrite::Done(d) => d,
            other => panic!("tạo phiếu: {other:?}"),
        };
        self.openings
            .post(draft.opening.id, self.user, &self.actor)
            .await
            .unwrap()
    }

    async fn posted(&self, lines: Vec<NewOpeningLine>) -> StockOpeningDetail {
        match self.post(lines).await {
            OpeningWrite::Done(d) => d,
            other => panic!("ghi sổ: {other:?}"),
        }
    }

    async fn cancel(&self, id: Uuid) {
        match self
            .openings
            .cancel(id, self.user, "nhập sai".into(), &self.actor)
            .await
            .unwrap()
        {
            OpeningWrite::Done(_) => {}
            other => panic!("huỷ: {other:?}"),
        }
    }

    /// `(mã thùng, lượng, trạng thái)` của lô theo STT.
    async fn summary(&self, lot: Uuid) -> Vec<(String, String, PackageStatus)> {
        self.packages
            .list_for_lot(lot)
            .await
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|p| (p.package_code, p.qty_base.normalize().to_string(), p.status))
            .collect()
    }

    async fn package_ids(&self, lot: Uuid) -> Vec<Uuid> {
        self.packages
            .list_for_lot(lot)
            .await
            .unwrap()
            .unwrap()
            .into_iter()
            .filter(|p| p.status == PackageStatus::Active)
            .map(|p| p.id)
            .collect()
    }

    async fn print(
        &self,
        kind: LabelKind,
        ids: &[Uuid],
        reason: Option<&str>,
    ) -> LabelWrite<Vec<PrintedLabel>> {
        self.packages
            .print(kind, ids, 2, reason.map(str::to_owned), self.user)
            .await
            .unwrap()
    }

    async fn print_rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM label_prints")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn lot_of(d: &StockOpeningDetail, i: usize) -> Uuid {
    d.lines[i].lot.as_ref().unwrap().id
}

fn done(w: LabelWrite<Vec<PrintedLabel>>) -> Vec<PrintedLabel> {
    match w {
        LabelWrite::Done(l) => l,
        other => panic!("cần in được, nhận {other:?}"),
    }
}

fn s(v: &[(&str, &str, PackageStatus)]) -> Vec<(String, String, PackageStatus)> {
    v.iter()
        .map(|(c, q, st)| ((*c).to_owned(), (*q).to_owned(), *st))
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn posting_creates_packages_and_cancel_voids_them(pool: PgPool) {
    let fx = Fx::new(pool).await;
    use PackageStatus::*;

    // Hai dòng cùng mã lô → một lô, STT thùng nối tiếp theo thứ tự dòng.
    let ob = fx
        .posted(vec![
            fx.line(fx.tt, "100", Some("L-1"), Some(3)),
            fx.line(fx.a01, "50", Some("L-1"), Some(2)),
            fx.line(fx.a01, "10", None, None),
        ])
        .await;
    let lot = lot_of(&ob, 0);
    assert_eq!(ob.lines[0].package_count, Some(3));
    assert_eq!(
        fx.summary(lot).await,
        s(&[
            ("L-1-001", "33", Active),
            ("L-1-002", "33", Active),
            ("L-1-003", "34", Active),
            ("L-1-004", "25", Active),
            ("L-1-005", "25", Active),
        ])
    );
    let sources: Vec<Option<Uuid>> = sqlx::query_scalar(
        "SELECT opening_line_id FROM packages WHERE lot_id = $1 ORDER BY seq_no",
    )
    .bind(lot)
    .fetch_all(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        sources,
        [
            ob.lines[0].id,
            ob.lines[0].id,
            ob.lines[0].id,
            ob.lines[1].id,
            ob.lines[1].id
        ]
        .map(Some)
    );
    // Dòng không khai số thùng → không có thùng.
    assert!(fx.summary(lot_of(&ob, 2)).await.is_empty());

    // Huỷ phiếu → thùng VOID; dùng lại mã lô → thùng mới tiếp STT, mã cũ không cấp lại.
    fx.cancel(ob.opening.id).await;
    let voided = fx.packages.list_for_lot(lot).await.unwrap().unwrap();
    assert!(voided.iter().all(|p| p.status == Void
        && p.void_reason.as_deref()
            == Some(format!("Huỷ phiếu {}", ob.opening.opening_number).as_str())
        && p.voided_at.is_some()));
    let again = fx
        .posted(vec![fx.line(fx.tt, "100", Some("L-1"), Some(2))])
        .await;
    assert_eq!(lot_of(&again, 0), lot);
    let after: Vec<_> = fx.summary(lot).await.into_iter().skip(5).collect();
    assert_eq!(
        after,
        s(&[("L-1-006", "50", Active), ("L-1-007", "50", Active)])
    );

    // Lượng quá nhỏ để chia (0,001 g = 0,000001 kg thành 2 thùng) → từ chối dòng khi ghi sổ.
    let mut tiny = fx.line(fx.tt, "0.001", None, Some(2));
    tiny.uom_id = fx.g;
    assert_eq!(
        fx.post(vec![fx.line(fx.tt, "1", None, None), tiny]).await,
        OpeningWrite::LinesRejected(vec![(2, OpeningLineRejection::PackageCountTooHigh)])
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn packages_are_replaceable_only_before_the_first_print(pool: PgPool) {
    let fx = Fx::new(pool).await;
    use PackageStatus::*;
    let ob = fx
        .posted(vec![fx.line(fx.tt, "100", Some("L-2"), None)])
        .await;
    let lot = lot_of(&ob, 0);
    let replace = |plan| fx.packages.replace(lot, plan, fx.user, &fx.actor);

    let PackageWrite::Done(p) = replace(PackagePlan::Count(4)).await.unwrap() else {
        panic!("chia 4 thùng");
    };
    assert_eq!(
        p.iter()
            .map(|p| p.qty_base.normalize().to_string())
            .collect::<Vec<_>>(),
        ["25"; 4]
    );
    assert_eq!(p[0].created_by.id, fx.user);
    assert_eq!(
        replace(PackagePlan::Quantities(vec![dec("50"), dec("40")]))
            .await
            .unwrap(),
        PackageWrite::TotalMismatch {
            expected: dec("100")
        }
    );
    assert!(matches!(
        replace(PackagePlan::Quantities(vec![dec("60"), dec("40")]))
            .await
            .unwrap(),
        PackageWrite::Done(_)
    ));
    // Thùng chưa in bị xoá hẳn → STT cấp lại từ 1.
    assert_eq!(
        fx.summary(lot).await,
        s(&[("L-2-001", "60", Active), ("L-2-002", "40", Active)])
    );

    let ids = fx.package_ids(lot).await;
    done(fx.print(LabelKind::Package, &ids[..1], None).await);
    assert_eq!(
        replace(PackagePlan::Count(2)).await.unwrap(),
        PackageWrite::AlreadyPrinted
    );
    assert_eq!(
        fx.packages
            .replace(Uuid::now_v7(), PackagePlan::Count(2), fx.user, &fx.actor)
            .await
            .unwrap(),
        PackageWrite::NotFound
    );
    // Huỷ phiếu: thùng (đã in) VOID không chặn, nhưng lô không còn lượng nhận.
    fx.cancel(ob.opening.id).await;
    assert_eq!(
        replace(PackagePlan::Count(2)).await.unwrap(),
        PackageWrite::NotReceived
    );
    assert!(
        fx.packages
            .list_for_lot(Uuid::now_v7())
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn printing_logs_every_label_and_reprints_need_a_reason(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx
        .posted(vec![fx.line(fx.tt, "100", Some("L-3"), Some(3))])
        .await;
    let lot = lot_of(&ob, 0);
    let ids = fx.package_ids(lot).await;

    // Nhãn thùng: lần đầu, dữ liệu đủ để in.
    let first = done(fx.print(LabelKind::Package, &ids[..2], None).await);
    assert_eq!(first.len(), 2);
    assert!(first.iter().all(|l| !l.is_reprint));
    assert_eq!(first[1].target_id, ids[1]);
    let LabelData::Package(label) = &first[1].data else {
        panic!("cần nhãn thùng");
    };
    assert_eq!(label.package_code, "L-3-002");
    assert_eq!((label.package_index, label.package_total), (2, 3));
    assert_eq!(
        (label.qty_base.normalize(), label.base_uom_code.as_str()),
        (dec("33"), "KG")
    );
    assert_eq!(
        (label.item_code.as_str(), label.lot_code.as_str()),
        ("GLY", "L-3")
    );
    assert_eq!(label.lot_status, LotStatus::Released);
    assert_eq!(
        label.source_number.as_deref(),
        Some(ob.opening.opening_number.as_str())
    );
    assert_eq!(fx.print_rows().await, 2);

    // In lại thiếu lý do → từ chối cả yêu cầu, không ghi gì.
    assert_eq!(
        fx.print(LabelKind::Package, &ids[1..], None).await,
        LabelWrite::ReasonRequired(vec!["L-3-002".into()])
    );
    assert_eq!(fx.print_rows().await, 2);
    let again = done(
        fx.print(LabelKind::Package, &ids[1..], Some("Nhãn rách"))
            .await,
    );
    assert_eq!(
        again.iter().map(|l| l.is_reprint).collect::<Vec<_>>(),
        [true, false]
    );
    let (copies, reason): (i32, Option<String>) = sqlx::query_as(
        "SELECT copies, reason FROM label_prints WHERE package_id = $1 AND is_reprint",
    )
    .bind(ids[1])
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!((copies, reason.as_deref()), (2, Some("Nhãn rách")));
    let listed = fx.packages.list_for_lot(lot).await.unwrap().unwrap();
    assert_eq!(
        listed.iter().map(|p| p.print_count).collect::<Vec<_>>(),
        [1, 2, 1]
    );
    assert!(listed[1].last_printed_at.is_some());

    // Nhãn trạng thái QC: đổi trạng thái → in lần đầu của trạng thái mới.
    done(fx.print(LabelKind::LotStatus, &[lot], None).await);
    assert_eq!(
        fx.print(LabelKind::LotStatus, &[lot], None).await,
        LabelWrite::ReasonRequired(vec!["L-3 (RELEASED)".into()])
    );
    PgLotRepo::new(fx.pool.clone())
        .change_status(
            lot,
            QcAction::Hold,
            fx.user,
            Some("Khiếu nại".into()),
            None,
            &fx.actor,
        )
        .await
        .unwrap();
    let held = done(fx.print(LabelKind::LotStatus, &[lot], None).await);
    assert!(!held[0].is_reprint);
    let LabelData::LotStatus(label) = &held[0].data else {
        panic!("cần nhãn trạng thái");
    };
    assert_eq!(label.status, LotStatus::Quarantine);
    assert_eq!(label.status_by.as_ref().unwrap().id, fx.user);
    assert!(label.status_at.is_some());

    // Nhãn vị trí.
    let bin = done(fx.print(LabelKind::Bin, &[fx.a01], None).await);
    let LabelData::Bin(b) = &bin[0].data else {
        panic!("cần nhãn vị trí");
    };
    assert_eq!(
        (
            b.location.code.as_str(),
            b.zone.code.as_str(),
            b.code.as_str()
        ),
        ("K1", "NL", "A01")
    );
    assert_eq!(
        fx.print(LabelKind::Bin, &[fx.tt, fx.a01], None).await,
        LabelWrite::ReasonRequired(vec!["K1/NL/A01".into()])
    );

    // Id lạ / thùng đã huỷ.
    let ghost = Uuid::now_v7();
    assert_eq!(
        fx.print(LabelKind::Package, &[ids[0], ghost], None).await,
        LabelWrite::NotFound(vec![ghost])
    );
    assert_eq!(
        fx.print(LabelKind::LotStatus, &[ids[0]], None).await,
        LabelWrite::NotFound(vec![ids[0]])
    );
    fx.cancel(ob.opening.id).await;
    assert_eq!(
        fx.print(LabelKind::Package, &ids, Some("x")).await,
        LabelWrite::PackagesVoid(vec!["L-3-001".into(), "L-3-002".into(), "L-3-003".into()])
    );

    // Nhật ký in chỉ ghi thêm.
    let err = sqlx::query("DELETE FROM label_prints")
        .execute(&fx.pool)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("chỉ được ghi thêm"), "{err}");
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_first_prints_record_only_one_first_print(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx
        .posted(vec![fx.line(fx.tt, "10", Some("L-4"), Some(1))])
        .await;
    let ids = fx.package_ids(lot_of(&ob, 0)).await;
    let (a, b) = tokio::join!(
        fx.print(LabelKind::Package, &ids, None),
        fx.print(LabelKind::Package, &ids, None)
    );
    let outcomes = [a, b];
    assert_eq!(
        outcomes
            .iter()
            .filter(|w| matches!(w, LabelWrite::Done(_)))
            .count(),
        1,
        "{outcomes:?}"
    );
    assert!(
        outcomes
            .iter()
            .any(|w| *w == LabelWrite::ReasonRequired(vec!["L-4-001".into()]))
    );
    assert_eq!(fx.print_rows().await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn scanning_a_code_returns_the_package_and_its_lot(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let ob = fx
        .posted(vec![
            fx.line(fx.tt, "30", Some("L-5"), Some(2)),
            fx.line(fx.a01, "20", Some("L-5"), None),
        ])
        .await;
    let scan = fx.packages.scan("L-5-002").await.unwrap().unwrap();
    assert_eq!(scan.package.package_code, "L-5-002");
    assert_eq!(scan.package.qty_base.normalize(), dec("15"));
    assert_eq!(scan.lot.lot.id, lot_of(&ob, 0));
    assert_eq!(scan.lot.lot.item.code, "GLY");
    assert_eq!(
        scan.lot
            .balances
            .iter()
            .map(|b| (b.bin.code.as_str(), b.qty_base.normalize()))
            .collect::<Vec<_>>(),
        [("A01", dec("20")), ("TT", dec("30"))]
    );
    assert!(fx.packages.scan("L-5-009").await.unwrap().is_none());

    // Quét mã bất kỳ: thùng → lô → vị trí `kho/khu/vị trí` → mã hàng.
    let Some(ScanTarget::Package(p)) = fx.packages.resolve("L-5-001").await.unwrap() else {
        panic!("mã thùng");
    };
    assert_eq!(p.package.package_code, "L-5-001");
    let Some(ScanTarget::Lot(l)) = fx.packages.resolve("L-5").await.unwrap() else {
        panic!("mã lô");
    };
    assert_eq!(l.lot.id, lot_of(&ob, 0));
    assert_eq!(l.balances.len(), 2);
    let Some(ScanTarget::Bin(b)) = fx.packages.resolve("K1/NL/A01").await.unwrap() else {
        panic!("vị trí");
    };
    assert_eq!(b.id, fx.a01);
    assert_eq!(
        (b.location.code.as_str(), b.zone.code.as_str()),
        ("K1", "NL")
    );
    let Some(ScanTarget::Item(i)) = fx.packages.resolve("GLY").await.unwrap() else {
        panic!("mã hàng");
    };
    assert_eq!(i.id, fx.gly);
    for unknown in ["K1/NL/B99", "K1/A01", "L-5-009", "XYZ"] {
        assert!(
            fx.packages.resolve(unknown).await.unwrap().is_none(),
            "{unknown}"
        );
    }
}
