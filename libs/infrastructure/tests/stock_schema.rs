//! Ràng buộc DB của nhập kho + sổ kho (chưa có repo): lô NCC (ngày tuỳ chọn, độ chính xác
//! tháng), lô nội bộ, phiếu nhập PO / trực tiếp (tiểu ngạch), sổ kho append-only, tồn không âm,
//! bút toán đảo, hàng không quản lý tồn kho, kiểm kê.
//! Chạy: cargo test -p infrastructure --test stock_schema  (cần DATABASE_URL)

use infrastructure::seed::system::sync_system;
use sqlx::{PgPool, postgres::PgArguments, query::Query};
use uuid::Uuid;

type Pg = sqlx::Postgres;

struct Fx {
    pool: PgPool,
    user: Uuid,
    kg: Uuid,
    /// Nguyên liệu, cần QC, theo lô.
    gly: Uuid,
    /// Cồn: chỉ có số lô NCC.
    eth: Uuid,
    /// Nước RO: không quản lý tồn kho.
    ro: Uuid,
    vendor: Uuid,
    /// Bin tạm trữ / bảo quản.
    temp: Uuid,
    keep: Uuid,
}

async fn id(pool: &PgPool, sql: &'static str) -> Uuid {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Tên ràng buộc (hoặc CONSTRAINT của RAISE trong trigger) của lỗi DB.
fn constraint(err: sqlx::Error) -> String {
    err.as_database_error()
        .and_then(|e| e.constraint().map(str::to_owned))
        .unwrap_or_else(|| format!("không phải lỗi ràng buộc: {err}"))
}

async fn fails(q: Query<'_, Pg, PgArguments>, pool: &PgPool) -> String {
    constraint(q.execute(pool).await.unwrap_err())
}

impl Fx {
    async fn new(pool: PgPool) -> Self {
        sync_system(&pool).await.unwrap();
        let user = id(
            &pool,
            "INSERT INTO users (email, username, status, password_hash) \
             VALUES ('kho@test.vn', 'kho', 'ACTIVE', 'x') RETURNING id",
        )
        .await;
        let kg = id(&pool, "SELECT id FROM uoms WHERE code = 'KG'").await;
        let item = |code: &'static str, tracked: bool| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar(
                    "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
                     requires_qc, is_stock_tracked) \
                     VALUES ($1, $1, 'RAW_MATERIAL', $2, $3, $3, $3) RETURNING id",
                )
                .bind(code)
                .bind(kg)
                .bind(tracked)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let gly = item("GLY", true).await;
        let eth = item("ETH", true).await;
        let ro = item("RO", false).await;
        let vendor = id(
            &pool,
            "INSERT INTO vendors (code, name) VALUES ('V1', 'NCC 1') RETURNING id",
        )
        .await;
        let location = id(
            &pool,
            "INSERT INTO locations (code, name) VALUES ('K1', 'Kho 1') RETURNING id",
        )
        .await;
        let zone: Uuid = sqlx::query_scalar(
            "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
             VALUES ($1, 'NL', 'Nguyên liệu', 'RAW_MATERIAL') RETURNING id",
        )
        .bind(location)
        .fetch_one(&pool)
        .await
        .unwrap();
        let bin = |code: &'static str, bin_type: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar(
                    "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
                     VALUES ($1, $2, $2, $3) RETURNING id",
                )
                .bind(zone)
                .bind(code)
                .bind(bin_type)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let temp = bin("A-TT", "TEMPORARY").await;
        let keep = bin("A-01", "PRESERVATION").await;
        Self {
            pool,
            user,
            kg,
            gly,
            eth,
            ro,
            vendor,
            temp,
            keep,
        }
    }

    async fn lot(&self, code: &str, item: Uuid, unit_cost: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO lots (lot_code, item_id, unit_cost_vnd, received_at) \
             VALUES ($1, $2, $3::NUMERIC, NOW()) RETURNING id",
        )
        .bind(code)
        .bind(item)
        .bind(unit_cost)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Phiếu nhập trực tiếp đã ghi sổ (có hoá đơn) + 1 dòng → id dòng.
    async fn gr_line(&self, item: Uuid, lot: Uuid, qty: &str) -> Uuid {
        let gr: Uuid = sqlx::query_scalar(
            "INSERT INTO goods_receipts (gr_number, source_type, seller_name, invoice_no, \
             invoice_date, received_by, status, posted_at, posted_by) \
             VALUES ('GR-' || left(gen_random_uuid()::TEXT, 8), 'DIRECT', 'Người bán', 'HD01', CURRENT_DATE, $1, \
             'POSTED', NOW(), $1) RETURNING id",
        )
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO goods_receipt_lines (gr_id, line_no, item_id, uom_id, uom_code, uom_name, \
             conversion_factor, received_qty, invoice_qty, storage_bin_id, lot_id, unit_cost) \
             VALUES ($1, 1, $2, $3, 'KG', 'Kilôgam', 1, $4::NUMERIC, $4::NUMERIC, $5, $6, 25000) \
             RETURNING id",
        )
        .bind(gr)
        .bind(item)
        .bind(self.kg)
        .bind(qty)
        .bind(self.temp)
        .bind(lot)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Phiếu xuất (nháp là đủ cho ràng buộc sổ) + 1 dòng → id dòng.
    async fn issue_line(&self, item: Uuid, lot: Uuid, bin: Uuid) -> Uuid {
        let issue: Uuid = sqlx::query_scalar(
            "INSERT INTO stock_issues (issue_number, issue_type, created_by) \
             VALUES ('GI-' || left(gen_random_uuid()::TEXT, 8), 'QC_SAMPLE', $1) RETURNING id",
        )
        .bind(self.user)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO stock_issue_lines (issue_id, line_no, item_id, lot_id, storage_bin_id, \
             uom_id, uom_code, uom_name, conversion_factor, qty, planned_qty) \
             VALUES ($1, 1, $2, $3, $4, $5, 'KG', 'Kilôgam', 1, 1, 1) RETURNING id",
        )
        .bind(issue)
        .bind(item)
        .bind(lot)
        .bind(bin)
        .bind(self.kg)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn balance(&self, lot: Uuid, bin: Uuid) -> Option<String> {
        sqlx::query_scalar(
            "SELECT qty_base::TEXT FROM stock_balances WHERE lot_id = $1 AND storage_bin_id = $2",
        )
        .bind(lot)
        .bind(bin)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }
}

/// Bút toán: (loại, lô, bin, số lượng, cột nguồn, id nguồn, dòng bị đảo).
#[allow(clippy::too_many_arguments)]
fn movement<'q>(
    fx: &Fx,
    kind: &'q str,
    item: Uuid,
    lot: Uuid,
    bin: Uuid,
    qty: &'q str,
    source_column: &'static str,
    source: Uuid,
    reverses: Option<Uuid>,
) -> Query<'q, Pg, PgArguments> {
    let sql: &'static str = match source_column {
        "gr_line_id" => {
            "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
             qty_base, unit_cost_vnd, created_by, reverses_movement_id, gr_line_id) \
             VALUES ($1, $2, $3, $4, $5::NUMERIC, 25000, $6, $7, $8)"
        }
        "issue_line_id" => {
            "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
             qty_base, unit_cost_vnd, created_by, reverses_movement_id, issue_line_id) \
             VALUES ($1, $2, $3, $4, $5::NUMERIC, 25000, $6, $7, $8)"
        }
        other => panic!("cột nguồn chưa hỗ trợ trong test: {other}"),
    };
    sqlx::query(sql)
        .bind(kind)
        .bind(item)
        .bind(lot)
        .bind(bin)
        .bind(qty)
        .bind(fx.user)
        .bind(reverses)
        .bind(source)
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn vendor_lots_have_optional_dates_month_precision_and_unique_codes(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let insert = |item: Uuid,
                  vendor: Option<Uuid>,
                  code: &'static str,
                  mfg: Option<&'static str>,
                  mfg_p: Option<&'static str>,
                  exp: Option<&'static str>,
                  exp_p: Option<&'static str>| {
        sqlx::query(
            "INSERT INTO vendor_lots (item_id, vendor_id, vendor_lot_code, mfg_date, \
             mfg_date_precision, expiry_date, expiry_date_precision) \
             VALUES ($1, $2, $3, $4::DATE, $5, $6::DATE, $7)",
        )
        .bind(item)
        .bind(vendor)
        .bind(code)
        .bind(mfg)
        .bind(mfg_p)
        .bind(exp)
        .bind(exp_p)
    };

    // Cồn: chỉ có số lô, không ngày; tiểu ngạch: không có NCC.
    insert(fx.eth, None, "ETH-2611", None, None, None, None)
        .execute(&fx.pool)
        .await
        .unwrap();
    // COA chỉ ghi mm/yyyy → ngày 01 + MONTH.
    insert(
        fx.gly,
        Some(fx.vendor),
        "G1",
        Some("2026-05-01"),
        Some("MONTH"),
        Some("2028-05-01"),
        Some("MONTH"),
    )
    .execute(&fx.pool)
    .await
    .unwrap();

    for (case, q, expected) in [
        (
            "có ngày mà thiếu độ chính xác",
            insert(fx.gly, None, "X1", Some("2026-05-03"), None, None, None),
            "chk_vendor_lots_mfg_date",
        ),
        (
            "MONTH nhưng không phải ngày 01",
            insert(
                fx.gly,
                None,
                "X2",
                None,
                None,
                Some("2028-05-15"),
                Some("MONTH"),
            ),
            "chk_vendor_lots_expiry_date",
        ),
        (
            "độ chính xác lạ",
            insert(
                fx.gly,
                None,
                "X3",
                Some("2026-05-01"),
                Some("YEAR"),
                None,
                None,
            ),
            "chk_vendor_lots_mfg_date",
        ),
        (
            "hạn trước ngày sản xuất",
            insert(
                fx.gly,
                None,
                "X4",
                Some("2026-05-10"),
                Some("DAY"),
                Some("2026-05-10"),
                Some("DAY"),
            ),
            "chk_vendor_lots_expiry_after_mfg",
        ),
        (
            "trùng số lô của cùng hàng khi không có NCC",
            insert(fx.eth, None, "ETH-2611", None, None, None, None),
            "uq_vendor_lots_item_vendor_code",
        ),
        (
            "số lô rỗng",
            insert(fx.eth, None, "  ", None, None, None, None),
            "chk_vendor_lots_code",
        ),
    ] {
        assert_eq!(fails(q, &fx.pool).await, expected, "{case}");
    }
    // Cùng số lô nhưng khác NCC / khác hàng → được.
    insert(fx.eth, Some(fx.vendor), "ETH-2611", None, None, None, None)
        .execute(&fx.pool)
        .await
        .unwrap();
    insert(fx.gly, None, "ETH-2611", None, None, None, None)
        .execute(&fx.pool)
        .await
        .unwrap();

    // Lô nội bộ chỉ gắn được lô NCC của chính hàng đó.
    let eth_vendor_lot: Uuid =
        sqlx::query_scalar("SELECT id FROM vendor_lots WHERE item_id = $1 AND vendor_id IS NULL")
            .bind(fx.eth)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    let q = sqlx::query(
        "INSERT INTO lots (lot_code, item_id, vendor_lot_id, unit_cost_vnd, received_at) \
         VALUES ('LOT-X', $1, $2, 0, NOW())",
    )
    .bind(fx.gly)
    .bind(eth_vendor_lot);
    assert_eq!(fails(q, &fx.pool).await, "fk_lots_vendor_lot");
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn lots_and_goods_receipts_enforce_status_source_and_invoice(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lot = fx.lot("LOT2611-0001", fx.gly, "25000").await;
    let status: String = sqlx::query_scalar("SELECT status FROM lots WHERE id = $1")
        .bind(lot)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    assert_eq!(status, "QUARANTINE");
    let q = sqlx::query("UPDATE lots SET status = 'RELEASED' WHERE id = $1").bind(lot);
    assert_eq!(fails(q, &fx.pool).await, "chk_lots_released");
    sqlx::query(
        "UPDATE lots SET status = 'RELEASED', released_at = NOW(), released_by = $2 WHERE id = $1",
    )
    .bind(lot)
    .bind(fx.user)
    .execute(&fx.pool)
    .await
    .unwrap();
    // Đã duyệt, kiểm lại không đạt → REJECTED (giữ người duyệt lần trước).
    sqlx::query(
        "UPDATE lots SET status = 'REJECTED', rejected_at = NOW(), rejected_by = $2 WHERE id = $1",
    )
    .bind(lot)
    .bind(fx.user)
    .execute(&fx.pool)
    .await
    .unwrap();
    let q = sqlx::query("INSERT INTO lots (lot_code, item_id, unit_cost_vnd, received_at) VALUES ('lot thường', $1, 0, NOW())")
        .bind(fx.gly);
    assert_eq!(fails(q, &fx.pool).await, "chk_lots_lot_code");

    let gr = |source: &'static str,
              vendor: Option<Uuid>,
              seller: Option<&'static str>,
              invoice: Option<&'static str>,
              status: &'static str| {
        sqlx::query(
            "INSERT INTO goods_receipts (gr_number, source_type, vendor_id, seller_name, invoice_no, \
             invoice_date, received_by, status, posted_at, posted_by) \
             VALUES ('GR-' || left(gen_random_uuid()::TEXT, 8), $1, $2, $3, $4, CASE WHEN $4 IS NULL THEN NULL ELSE CURRENT_DATE END, \
             $5, $6, CASE WHEN $6 = 'DRAFT' THEN NULL ELSE NOW() END, CASE WHEN $6 = 'DRAFT' THEN NULL ELSE $5 END)",
        )
        .bind(source)
        .bind(vendor)
        .bind(seller)
        .bind(invoice)
        .bind(fx.user)
        .bind(status)
    };
    // Tiểu ngạch: không NCC, có tên người bán; nháp chưa cần hoá đơn.
    gr(
        "DIRECT",
        None,
        Some("Cửa khẩu Lạng Sơn - bà A"),
        None,
        "DRAFT",
    )
    .execute(&fx.pool)
    .await
    .unwrap();
    gr("DIRECT", None, Some("Bà A"), Some("0001234"), "POSTED")
        .execute(&fx.pool)
        .await
        .unwrap();
    gr("PURCHASE_ORDER", Some(fx.vendor), None, None, "POSTED")
        .execute(&fx.pool)
        .await
        .unwrap();
    for (case, q, expected) in [
        (
            "không NCC, không người bán",
            gr("DIRECT", None, Some("  "), None, "DRAFT"),
            "chk_goods_receipts_seller",
        ),
        (
            "theo PO mà không có NCC",
            gr("PURCHASE_ORDER", None, Some("x"), None, "DRAFT"),
            "chk_goods_receipts_vendor",
        ),
        (
            "mua trực tiếp ghi sổ thiếu hoá đơn",
            gr("DIRECT", None, Some("Bà A"), None, "POSTED"),
            "chk_goods_receipts_invoice",
        ),
        (
            "số hoá đơn rỗng",
            gr("DIRECT", None, Some("Bà A"), Some(" "), "DRAFT"),
            "chk_goods_receipts_invoice",
        ),
        (
            "nguồn lạ",
            gr("GIFT", Some(fx.vendor), None, None, "DRAFT"),
            "chk_goods_receipts_source_type",
        ),
    ] {
        assert_eq!(fails(q, &fx.pool).await, expected, "{case}");
    }
    let q = sqlx::query(
        "INSERT INTO goods_receipts (gr_number, source_type, vendor_id, received_by, status) \
         VALUES ('GR-X', 'PURCHASE_ORDER', $1, $2, 'POSTED')",
    )
    .bind(fx.vendor)
    .bind(fx.user);
    assert_eq!(fails(q, &fx.pool).await, "chk_goods_receipts_posted");
    let q = sqlx::query(
        "INSERT INTO goods_receipts (gr_number, source_type, vendor_id, received_by, status, \
         posted_at, posted_by, cancelled_at, cancelled_by) \
         VALUES ('GR-Y', 'PURCHASE_ORDER', $1, $2, 'CANCELLED', NOW(), $2, NOW(), $2)",
    )
    .bind(fx.vendor)
    .bind(fx.user);
    assert_eq!(fails(q, &fx.pool).await, "chk_goods_receipts_cancelled");
    let q = sqlx::query(
        "INSERT INTO goods_receipts (gr_number, source_type, vendor_id, received_by, exchange_rate) \
         VALUES ('GR-Z', 'PURCHASE_ORDER', $1, $2, 25000)",
    )
    .bind(fx.vendor)
    .bind(fx.user);
    assert_eq!(fails(q, &fx.pool).await, "chk_goods_receipts_vnd_rate");

    // Dòng: số lượng theo đơn vị chính + thành tiền làm tròn 2 chữ số.
    let line = fx.gr_line(fx.gly, lot, "2.5").await;
    let (base, amount): (String, String) = sqlx::query_as(
        "SELECT received_qty_base::TEXT, line_amount::TEXT FROM goods_receipt_lines WHERE id = $1",
    )
    .bind(line)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!((base.as_str(), amount.as_str()), ("2.500000", "62500.00"));
    // Lô của hàng khác / một lô cho hai dòng → bị chặn.
    let eth_lot = fx.lot("LOT2611-0002", fx.eth, "1").await;
    let q = sqlx::query("UPDATE goods_receipt_lines SET lot_id = $2 WHERE id = $1")
        .bind(line)
        .bind(eth_lot);
    assert_eq!(fails(q, &fx.pool).await, "fk_goods_receipt_lines_lot");
    let gr_id: Uuid = sqlx::query_scalar("SELECT gr_id FROM goods_receipt_lines WHERE id = $1")
        .bind(line)
        .fetch_one(&fx.pool)
        .await
        .unwrap();
    let q = sqlx::query(
        "INSERT INTO goods_receipt_lines (gr_id, line_no, item_id, uom_id, uom_code, uom_name, \
         conversion_factor, received_qty, invoice_qty, storage_bin_id, lot_id) \
         VALUES ($1, 2, $2, $3, 'KG', 'Kilôgam', 1, 1, 1, $4, $5)",
    )
    .bind(gr_id)
    .bind(fx.gly)
    .bind(fx.kg)
    .bind(fx.temp)
    .bind(lot);
    assert_eq!(fails(q, &fx.pool).await, "uq_goods_receipt_lines_lot_id");
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn ledger_is_append_only_and_keeps_balances_non_negative(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lot = fx.lot("LOT2611-0001", fx.gly, "25000").await;
    let gr_line = fx.gr_line(fx.gly, lot, "100").await;
    let issue_line = fx.issue_line(fx.gly, lot, fx.temp).await;

    let receipt: Uuid = sqlx::query_scalar(
        "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, qty_base, \
         unit_cost_vnd, created_by, gr_line_id) VALUES ('RECEIPT', $1, $2, $3, 100, 25000, $4, $5) \
         RETURNING id",
    )
    .bind(fx.gly)
    .bind(lot)
    .bind(fx.temp)
    .bind(fx.user)
    .bind(gr_line)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        fx.balance(lot, fx.temp).await.as_deref(),
        Some("100.000000")
    );
    let value: String =
        sqlx::query_scalar("SELECT value_vnd::TEXT FROM inventory_movements WHERE id = $1")
            .bind(receipt)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert_eq!(value, "2500000.00");

    let issue: Uuid = sqlx::query_scalar(
        "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, qty_base, \
         unit_cost_vnd, created_by, issue_line_id) VALUES ('ISSUE', $1, $2, $3, -30, 25000, $4, $5) \
         RETURNING id",
    )
    .bind(fx.gly)
    .bind(lot)
    .bind(fx.temp)
    .bind(fx.user)
    .bind(issue_line)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(fx.balance(lot, fx.temp).await.as_deref(), Some("70.000000"));

    // Xuất quá tồn / xuất ở bin không có hàng → bị từ chối, tồn không đổi.
    let q = movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.temp,
        "-80",
        "issue_line_id",
        issue_line,
        None,
    );
    assert_eq!(fails(q, &fx.pool).await, "chk_stock_balances_qty");
    let q = movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.keep,
        "-1",
        "issue_line_id",
        issue_line,
        None,
    );
    assert_eq!(fails(q, &fx.pool).await, "chk_stock_balances_qty");
    assert_eq!(fx.balance(lot, fx.temp).await.as_deref(), Some("70.000000"));
    assert_eq!(fx.balance(lot, fx.keep).await, None);

    // Append-only.
    let q = sqlx::query("UPDATE inventory_movements SET qty_base = 1 WHERE id = $1").bind(receipt);
    assert_eq!(
        fails(q, &fx.pool).await,
        "chk_inventory_movements_append_only"
    );
    let q = sqlx::query("DELETE FROM inventory_movements WHERE id = $1").bind(receipt);
    assert_eq!(
        fails(q, &fx.pool).await,
        "chk_inventory_movements_append_only"
    );

    // Chiều số lượng, nguồn chứng từ, lô đúng hàng, hàng không quản lý tồn kho.
    let q = movement(
        &fx,
        "RECEIPT",
        fx.gly,
        lot,
        fx.temp,
        "-5",
        "gr_line_id",
        gr_line,
        None,
    );
    assert_eq!(
        fails(q, &fx.pool).await,
        "chk_inventory_movements_direction"
    );
    let q = movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.temp,
        "5",
        "issue_line_id",
        issue_line,
        None,
    );
    assert_eq!(
        fails(q, &fx.pool).await,
        "chk_inventory_movements_direction"
    );
    let q = sqlx::query(
        "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, qty_base, \
         unit_cost_vnd, created_by) VALUES ('ADJUSTMENT', $1, $2, $3, 1, 0, $4)",
    )
    .bind(fx.gly)
    .bind(lot)
    .bind(fx.temp)
    .bind(fx.user);
    assert_eq!(fails(q, &fx.pool).await, "chk_inventory_movements_source");
    let q = sqlx::query(
        "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, qty_base, \
         unit_cost_vnd, created_by, gr_line_id, issue_line_id) \
         VALUES ('ADJUSTMENT', $1, $2, $3, 1, 0, $4, $5, $6)",
    )
    .bind(fx.gly)
    .bind(lot)
    .bind(fx.temp)
    .bind(fx.user)
    .bind(gr_line)
    .bind(issue_line);
    assert_eq!(fails(q, &fx.pool).await, "chk_inventory_movements_source");
    let q = movement(
        &fx,
        "RECEIPT",
        fx.eth,
        lot,
        fx.temp,
        "5",
        "gr_line_id",
        gr_line,
        None,
    );
    assert_eq!(fails(q, &fx.pool).await, "fk_inventory_movements_lot");
    let ro_lot = fx.lot("LOT-RO", fx.ro, "0").await;
    let q = movement(
        &fx,
        "RECEIPT",
        fx.ro,
        ro_lot,
        fx.temp,
        "5",
        "gr_line_id",
        gr_line,
        None,
    );
    assert_eq!(
        fails(q, &fx.pool).await,
        "chk_inventory_movements_stock_tracked"
    );

    // Bút toán đảo: khớp dòng gốc, ngược dấu, chỉ một lần.
    let q = movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.temp,
        "20",
        "issue_line_id",
        issue_line,
        Some(issue),
    );
    assert_eq!(fails(q, &fx.pool).await, "chk_inventory_movements_reversal");
    let q = movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.keep,
        "30",
        "issue_line_id",
        issue_line,
        Some(issue),
    );
    assert_eq!(fails(q, &fx.pool).await, "chk_inventory_movements_reversal");
    movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.temp,
        "30",
        "issue_line_id",
        issue_line,
        Some(issue),
    )
    .execute(&fx.pool)
    .await
    .unwrap();
    assert_eq!(
        fx.balance(lot, fx.temp).await.as_deref(),
        Some("100.000000")
    );
    let q = movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.temp,
        "30",
        "issue_line_id",
        issue_line,
        Some(issue),
    );
    assert_eq!(fails(q, &fx.pool).await, "uq_inventory_movements_reverses");
    // Không đảo một bút toán đảo.
    let reversal: Uuid =
        sqlx::query_scalar("SELECT id FROM inventory_movements WHERE reverses_movement_id = $1")
            .bind(issue)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    // Trigger BEFORE INSERT chạy trước CHECK → báo lỗi bút toán đảo (rõ nghĩa hơn lỗi chiều).
    let q = movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.temp,
        "-30",
        "issue_line_id",
        issue_line,
        Some(reversal),
    );
    assert_eq!(fails(q, &fx.pool).await, "chk_inventory_movements_reversal");
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn concurrent_issues_cannot_overdraw_a_lot(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lot = fx.lot("LOT2611-0001", fx.gly, "25000").await;
    let gr_line = fx.gr_line(fx.gly, lot, "80").await;
    let issue_line = fx.issue_line(fx.gly, lot, fx.temp).await;
    movement(
        &fx,
        "RECEIPT",
        fx.gly,
        lot,
        fx.temp,
        "80",
        "gr_line_id",
        gr_line,
        None,
    )
    .execute(&fx.pool)
    .await
    .unwrap();

    // Giao dịch 1 trừ 60 và giữ khoá dòng tồn; giao dịch 2 trừ 60 phải chờ rồi thất bại.
    let mut tx1 = fx.pool.begin().await.unwrap();
    movement(
        &fx,
        "ISSUE",
        fx.gly,
        lot,
        fx.temp,
        "-60",
        "issue_line_id",
        issue_line,
        None,
    )
    .execute(&mut *tx1)
    .await
    .unwrap();
    let pool = fx.pool.clone();
    let (item, user, bin) = (fx.gly, fx.user, fx.temp);
    let second = tokio::spawn(async move {
        sqlx::query(
            "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
             qty_base, unit_cost_vnd, created_by, issue_line_id) \
             VALUES ('ISSUE', $1, $2, $3, -60, 25000, $4, $5)",
        )
        .bind(item)
        .bind(lot)
        .bind(bin)
        .bind(user)
        .bind(issue_line)
        .execute(&pool)
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!second.is_finished(), "giao dịch 2 phải chờ khoá dòng tồn");
    tx1.commit().await.unwrap();
    let err = second.await.unwrap().unwrap_err();
    assert_eq!(constraint(err), "chk_stock_balances_qty");
    assert_eq!(fx.balance(lot, fx.temp).await.as_deref(), Some("20.000000"));
    let movements: i64 =
        sqlx::query_scalar("SELECT count(*) FROM inventory_movements WHERE lot_id = $1")
            .bind(lot)
            .fetch_one(&fx.pool)
            .await
            .unwrap();
    assert_eq!(movements, 2);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn stock_documents_check_status_and_compute_differences(pool: PgPool) {
    let fx = Fx::new(pool).await;
    let lot = fx.lot("LOT2611-0001", fx.gly, "25000").await;
    let location: Uuid = sqlx::query_scalar("SELECT id FROM locations WHERE code = 'K1'")
        .fetch_one(&fx.pool)
        .await
        .unwrap();

    // Kiểm kê: đang đếm phải có người + giờ bắt đầu; chênh lệch tự tính.
    let q = sqlx::query(
        "INSERT INTO stock_counts (count_number, location_id, status, created_by) \
         VALUES ('SC-1', $1, 'COUNTING', $2)",
    )
    .bind(location)
    .bind(fx.user);
    assert_eq!(fails(q, &fx.pool).await, "chk_stock_counts_started");
    let q = sqlx::query(
        "INSERT INTO stock_counts (count_number, location_id, storage_bin_id, created_by) \
         VALUES ('SC-2', $1, $2, $3)",
    )
    .bind(location)
    .bind(fx.temp)
    .bind(fx.user);
    assert_eq!(
        fails(q, &fx.pool).await,
        "chk_stock_counts_scope",
        "bin phải đi kèm khu vực"
    );
    let count: Uuid = sqlx::query_scalar(
        "INSERT INTO stock_counts (count_number, location_id, status, started_at, started_by, \
         created_by) VALUES ('SC-3', $1, 'COUNTING', NOW(), $2, $2) RETURNING id",
    )
    .bind(location)
    .bind(fx.user)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    let diff: Option<String> = sqlx::query_scalar(
        "INSERT INTO stock_count_lines (count_id, line_no, item_id, lot_id, storage_bin_id, \
         system_qty_base, counted_qty_base, counted_at, counted_by) \
         VALUES ($1, 1, $2, $3, $4, 70, 68.5, NOW(), $5) RETURNING diff_qty_base::TEXT",
    )
    .bind(count)
    .bind(fx.gly)
    .bind(lot)
    .bind(fx.temp)
    .bind(fx.user)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    assert_eq!(diff.as_deref(), Some("-1.500000"));
    let q = sqlx::query(
        "INSERT INTO stock_count_lines (count_id, line_no, item_id, lot_id, storage_bin_id, \
         system_qty_base, counted_qty_base) VALUES ($1, 2, $2, $3, $4, 1, 1)",
    )
    .bind(count)
    .bind(fx.gly)
    .bind(lot)
    .bind(fx.keep)
    .bind(fx.user);
    assert_eq!(
        fails(q, &fx.pool).await,
        "chk_stock_count_lines_counted",
        "đếm phải có người + giờ"
    );

    // Xuất kho: sản xuất phải gắn lệnh SX; trả hàng cần bên nhận.
    for (issue_type, expected) in [
        ("PRODUCTION", "chk_stock_issues_production_order"),
        ("RETURN_VENDOR", "chk_stock_issues_return_vendor"),
        ("LOAN", "chk_stock_issues_issue_type"),
    ] {
        let q = sqlx::query(
            "INSERT INTO stock_issues (issue_number, issue_type, created_by) \
             VALUES ('GI-' || $1, $1, $2)",
        )
        .bind(issue_type)
        .bind(fx.user);
        assert_eq!(fails(q, &fx.pool).await, expected, "{issue_type}");
    }
    sqlx::query(
        "INSERT INTO stock_issues (issue_number, issue_type, counterparty, created_by) \
         VALUES ('GI-R', 'RETURN_VENDOR', 'Người bán tiểu ngạch', $1)",
    )
    .bind(fx.user)
    .execute(&fx.pool)
    .await
    .unwrap();

    // Chuyển kho: hai bin phải khác nhau. Tồn đầu: mã lô cũ đúng định dạng.
    let transfer: Uuid = sqlx::query_scalar(
        "INSERT INTO stock_transfers (transfer_number, created_by) VALUES ('ST-1', $1) RETURNING id",
    )
    .bind(fx.user)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    let q = sqlx::query(
        "INSERT INTO stock_transfer_lines (transfer_id, line_no, item_id, lot_id, from_bin_id, \
         to_bin_id, uom_id, uom_code, uom_name, conversion_factor, qty) \
         VALUES ($1, 1, $2, $3, $4, $4, $5, 'KG', 'Kilôgam', 1, 1)",
    )
    .bind(transfer)
    .bind(fx.gly)
    .bind(lot)
    .bind(fx.temp)
    .bind(fx.kg);
    assert_eq!(
        fails(q, &fx.pool).await,
        "chk_stock_transfer_lines_bins_differ"
    );
    let opening: Uuid = sqlx::query_scalar(
        "INSERT INTO stock_openings (opening_number, opening_date, created_by) \
         VALUES ('OB-1', CURRENT_DATE, $1) RETURNING id",
    )
    .bind(fx.user)
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    let q = sqlx::query(
        "INSERT INTO stock_opening_lines (opening_id, line_no, item_id, storage_bin_id, uom_id, \
         uom_code, uom_name, conversion_factor, qty, lot_code, unit_cost_vnd) \
         VALUES ($1, 1, $2, $3, $4, 'KG', 'Kilôgam', 1, 10, 'lô cũ', 1000)",
    )
    .bind(opening)
    .bind(fx.gly)
    .bind(fx.keep)
    .bind(fx.kg);
    assert_eq!(fails(q, &fx.pool).await, "chk_stock_opening_lines_lot_code");
}
