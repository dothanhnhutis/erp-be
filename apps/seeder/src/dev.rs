//! Dữ liệu giả cho dev (chỉ biên dịch khi bật feature `dev-fixtures`).
//! Sinh theo chỉ số → mọi máy dev có cùng dữ liệu; chạy lại không tạo trùng.

use anyhow::{Context, Result, bail};
use application::security::password::hash_password;
use domain::{
    entities::purchase_order::Currency,
    permissions::codes,
    repositories::purchasing::{NewPoLine, NewPurchaseOrder, PoWrite, PurchaseOrderRepo},
};
use infrastructure::{repositories::purchasing::purchase_order::PgPurchaseOrderRepo, seed};
use rust_decimal::Decimal;
use shared::config::AppEnv;
use sqlx::{PgPool, postgres::PgConnectOptions};
use std::str::FromStr;
use uuid::Uuid;

/// Mật khẩu chung của mọi user giả.
pub const DEV_PASSWORD: &str = "Password@123";
const USER_COUNT: usize = 20;

struct SampleRole {
    name: &'static str,
    description: &'static str,
    permissions: &'static [&'static str],
}

/// Danh sách "vai trò được gán" mẫu (theo tên): Nhân sự gán được mọi vai trò nghiệp vụ dù không
/// có quyền nghiệp vụ nào, nhưng không gán được Nhân sự (hai Nhân sự không quản lý được nhau).
const SAMPLE_GRANTS: &[(&str, &[&str])] = &[(
    "Nhân sự",
    &[
        "Kế toán",
        "Thủ kho",
        "Mua hàng",
        "QC",
        "Sản xuất",
        "Kế toán trưởng",
    ],
)];

const SAMPLE_ROLES: &[SampleRole] = &[
    SampleRole {
        name: "Nhân sự",
        description: "Quản lý tài khoản nhân viên",
        permissions: &[
            codes::USER_VIEW,
            codes::USER_CREATE,
            codes::USER_UPDATE,
            codes::USER_ROLE_ASSIGN,
            codes::USER_DEACTIVATE,
            codes::USER_SESSION_REVOKE,
        ],
    },
    // Kế toán ghi sổ tồn đầu kỳ (giá vốn); thủ kho lập phiếu. Phiếu nhập: thủ kho lập + ghi sổ
    // (nhận hàng thực tế), kế toán xem (giá vốn, hoá đơn). Điều chỉnh / kiểm kê: thủ kho lập +
    // đếm (đếm mù), kế toán duyệt ghi sổ. Kế toán khoá sổ kho theo tháng.
    SampleRole {
        name: "Kế toán",
        description: "Phòng kế toán",
        permissions: &[
            codes::USER_VIEW,
            codes::STOCK_VIEW,
            codes::STOCK_OPENING_VIEW,
            codes::STOCK_OPENING_POST,
            codes::GOODS_RECEIPT_VIEW,
            codes::STOCK_TRANSFER_VIEW,
            codes::STOCK_ISSUE_VIEW,
            codes::STOCK_ADJUSTMENT_VIEW,
            codes::STOCK_ADJUSTMENT_POST,
            codes::STOCK_COUNT_VIEW,
            codes::STOCK_COUNT_POST,
            codes::INVENTORY_PERIOD_CLOSE,
            codes::PURCHASE_ORDER_VIEW,
            codes::VENDOR_VIEW,
            codes::VENDOR_INVOICE_VIEW,
            codes::VENDOR_INVOICE_CREATE,
            codes::VENDOR_INVOICE_UPDATE,
            codes::VENDOR_INVOICE_DELETE,
            codes::VENDOR_INVOICE_POST,
            codes::BOM_VIEW,
            codes::PRODUCTION_ORDER_VIEW,
        ],
    },
    SampleRole {
        name: "Thủ kho",
        description: "Quản lý kho",
        permissions: &[
            codes::WAREHOUSE_VIEW,
            codes::WAREHOUSE_CREATE,
            codes::WAREHOUSE_UPDATE,
            codes::ITEM_VIEW,
            codes::STOCK_VIEW,
            codes::LOT_UPDATE,
            codes::STOCK_OPENING_VIEW,
            codes::STOCK_OPENING_CREATE,
            codes::STOCK_OPENING_UPDATE,
            codes::STOCK_OPENING_DELETE,
            codes::PURCHASE_ORDER_VIEW,
            codes::VENDOR_VIEW,
            codes::GOODS_RECEIPT_VIEW,
            codes::GOODS_RECEIPT_CREATE,
            codes::GOODS_RECEIPT_UPDATE,
            codes::GOODS_RECEIPT_DELETE,
            codes::GOODS_RECEIPT_POST,
            codes::STOCK_TRANSFER_VIEW,
            codes::STOCK_TRANSFER_CREATE,
            codes::STOCK_TRANSFER_UPDATE,
            codes::STOCK_TRANSFER_DELETE,
            codes::STOCK_TRANSFER_POST,
            codes::STOCK_ISSUE_VIEW,
            codes::STOCK_ISSUE_CREATE,
            codes::STOCK_ISSUE_UPDATE,
            codes::STOCK_ISSUE_DELETE,
            codes::STOCK_ISSUE_POST,
            codes::STOCK_ADJUSTMENT_VIEW,
            codes::STOCK_ADJUSTMENT_CREATE,
            codes::STOCK_ADJUSTMENT_UPDATE,
            codes::STOCK_ADJUSTMENT_DELETE,
            codes::STOCK_COUNT_VIEW,
            codes::STOCK_COUNT_CREATE,
            codes::STOCK_COUNT_UPDATE,
            codes::STOCK_COUNT_DELETE,
            codes::LABEL_PRINT,
            codes::STOCK_ALERT_RECEIVE,
            codes::BOM_VIEW,
            codes::PRODUCTION_ORDER_VIEW,
        ],
    },
    // Không có PURCHASE_ORDER_CONFIRM: người lập phiếu khác người duyệt.
    SampleRole {
        name: "Mua hàng",
        description: "Nhân viên mua hàng: quản lý nhà cung cấp, lập phiếu mua hàng",
        permissions: &[
            codes::ITEM_VIEW,
            codes::VENDOR_VIEW,
            codes::VENDOR_CREATE,
            codes::VENDOR_UPDATE,
            codes::PURCHASE_ORDER_VIEW,
            codes::PURCHASE_ORDER_CREATE,
            codes::PURCHASE_ORDER_UPDATE,
            codes::PURCHASE_ORDER_DELETE,
            codes::STOCK_VIEW,
            codes::GOODS_RECEIPT_VIEW,
            codes::VENDOR_INVOICE_VIEW,
            codes::STOCK_ALERT_RECEIVE,
            codes::PRODUCTION_ORDER_VIEW,
        ],
    },
    // Nhận thông báo lô chờ kiểm nghiệm; duyệt / loại / tạm giữ lô; in nhãn trạng thái QC. Không
    // chuyển kho: thủ kho cất hàng sau khi nhận thông báo lô đã duyệt / không đạt.
    SampleRole {
        name: "QC",
        description: "Kiểm soát chất lượng: kiểm nghiệm, duyệt / loại lô, xác nhận cân",
        permissions: &[
            codes::ITEM_VIEW,
            codes::STOCK_VIEW,
            codes::LOT_QC,
            codes::LABEL_PRINT,
            codes::GOODS_RECEIPT_VIEW,
            codes::STOCK_OPENING_VIEW,
            codes::STOCK_ALERT_RECEIVE,
            codes::BOM_VIEW,
            codes::BOM_APPROVE,
            codes::PRODUCTION_ORDER_VIEW,
            codes::STOCK_ISSUE_VIEW,
            codes::STOCK_ISSUE_WEIGH,
        ],
    },
    // Lập công thức (QC duyệt), lập / phát / hoàn thành lệnh; nhập số cân thực tế + xác nhận cân
    // dòng phiếu xuất do thủ kho lập (người xác nhận khác người cân). Không tự xuất / ghi sổ kho.
    SampleRole {
        name: "Sản xuất",
        description: "Phòng sản xuất: công thức, lệnh sản xuất, cân nguyên vật liệu",
        permissions: &[
            codes::ITEM_VIEW,
            codes::STOCK_VIEW,
            codes::BOM_VIEW,
            codes::BOM_CREATE,
            codes::BOM_UPDATE,
            codes::BOM_DELETE,
            codes::PRODUCTION_ORDER_VIEW,
            codes::PRODUCTION_ORDER_CREATE,
            codes::PRODUCTION_ORDER_UPDATE,
            codes::PRODUCTION_ORDER_DELETE,
            codes::PRODUCTION_ORDER_RELEASE,
            codes::PRODUCTION_ORDER_COMPLETE,
            codes::STOCK_ISSUE_VIEW,
            codes::STOCK_ISSUE_WEIGH,
            codes::LABEL_PRINT,
        ],
    },
    // Duyệt hoá đơn NCC lệch giá / lượng do kế toán lập (người duyệt khác người lập). Để cuối
    // danh sách: user mẫu nhận role theo thứ tự (`i % số role`), thêm ở giữa sẽ đổi role của
    // user01..05.
    SampleRole {
        name: "Kế toán trưởng",
        description: "Duyệt hoá đơn nhà cung cấp lệch so với phiếu nhập / PO",
        permissions: &[
            codes::STOCK_VIEW,
            codes::GOODS_RECEIPT_VIEW,
            codes::PURCHASE_ORDER_VIEW,
            codes::VENDOR_VIEW,
            codes::VENDOR_INVOICE_VIEW,
            codes::VENDOR_INVOICE_POST,
            codes::VENDOR_INVOICE_APPROVE,
        ],
    },
];

struct SampleWarehouse {
    code: &'static str,
    name: &'static str,
    address: &'static str,
    zones: &'static [SampleZone],
}

struct SampleZone {
    code: &'static str,
    name: &'static str,
    zone_type: &'static str,
    /// (mã vị trí, loại vị trí)
    bins: &'static [(&'static str, &'static str)],
}

const SAMPLE_WAREHOUSES: &[SampleWarehouse] = &[
    SampleWarehouse {
        code: "KHO01",
        name: "Kho nhà máy",
        address: "Lô A1, KCN Tân Tạo, TP.HCM",
        zones: &[
            SampleZone {
                code: "NL",
                name: "Khu nguyên liệu",
                zone_type: "RAW_MATERIAL",
                bins: &[("A-01", "PRESERVATION"), ("A-02", "PRESERVATION"), ("A-TT", "TEMPORARY")],
            },
            SampleZone {
                code: "BB",
                name: "Khu bao bì",
                zone_type: "PACKAGING",
                bins: &[("B-01", "PRESERVATION"), ("B-02", "PRESERVATION")],
            },
            SampleZone {
                code: "TP",
                name: "Khu thành phẩm",
                zone_type: "FINISHED_GOOD",
                bins: &[("C-01", "PRESERVATION"), ("C-TR", "RETURNS"), ("C-HUY", "DISPOSAL")],
            },
            SampleZone {
                code: "BTP",
                name: "Khu bán thành phẩm",
                zone_type: "SEMI_FINISHED",
                bins: &[("E-01", "PRESERVATION")],
            },
            SampleZone {
                code: "DM",
                name: "Khu dung môi",
                zone_type: "SOLVENT",
                bins: &[("D-01", "PRESERVATION")],
            },
        ],
    },
    SampleWarehouse {
        code: "KHO02",
        name: "Kho chi nhánh Bình Dương",
        address: "KCN VSIP 1, Bình Dương",
        zones: &[
            SampleZone {
                code: "TP",
                name: "Khu thành phẩm",
                zone_type: "FINISHED_GOOD",
                bins: &[("A-01", "PRESERVATION"), ("A-02", "PRESERVATION")],
            },
            SampleZone {
                code: "TT",
                name: "Khu tạm trữ",
                zone_type: "RAW_MATERIAL",
                bins: &[("T-01", "TEMPORARY")],
            },
        ],
    },
];

/// Đơn vị bao bì mẫu (PACK). Đơn vị chuẩn (KG, G, L, PCS...) do bước `system` tạo.
const SAMPLE_PACK_UOMS: &[(&str, &str)] = &[
    ("THUNG", "Thùng"),
    ("HOP", "Hộp"),
    ("CHAI", "Chai"),
    ("TUYP", "Tuýp"),
    ("HU", "Hũ"),
];

/// Tồn tối thiểu + lượng đặt gợi ý mẫu (đơn vị chính): (mã hàng, tối thiểu, đặt gợi ý).
const SAMPLE_STOCK_LEVELS: &[(&str, &str, &str)] = &[
    ("NL-GLY", "50", "200"),
    ("NL-NIA", "5", "25"),
    ("BB-CHAI50", "2000", "10000"),
];

/// Số tháng hạn dùng của hàng tự sản xuất mẫu (HSD lô ra = NSX + số tháng).
const SAMPLE_SHELF_LIFE: &[(&str, i32)] = &[("BTP-SERUM", 12), ("TP-SERUM30", 24)];

struct SampleItem {
    code: &'static str,
    name: &'static str,
    alias: Option<&'static str>,
    item_type: &'static str,
    base_uom: &'static str,
    is_lot_managed: bool,
    /// `false` = không nhập / xuất kho (vd nước RO): không lô, không kiểm nhập, không mua.
    stock_tracked: bool,
    /// (mã đơn vị, hệ số về đơn vị chính) — chỉ PACK hoặc khác nhóm.
    conversions: &'static [(&'static str, &'static str)],
}

const SAMPLE_ITEMS: &[SampleItem] = &[
    // Nhà máy tự lọc, dùng thẳng trong sản xuất: không nhập kho, không mua.
    SampleItem {
        code: "NL-RO",
        name: "Nước RO (nước tinh khiết)",
        alias: Some("Purified water"),
        item_type: "RAW_MATERIAL",
        base_uom: "KG",
        is_lot_managed: false,
        stock_tracked: false,
        conversions: &[],
    },
    SampleItem {
        code: "NL-GLY",
        name: "Glycerin 99,5%",
        alias: Some("Glycerol"),
        item_type: "RAW_MATERIAL",
        base_uom: "KG",
        is_lot_managed: true,
        stock_tracked: true,
        conversions: &[],
    },
    SampleItem {
        code: "NL-NIA",
        name: "Niacinamide",
        alias: Some("Vitamin B3"),
        item_type: "RAW_MATERIAL",
        base_uom: "KG",
        is_lot_managed: true,
        stock_tracked: true,
        conversions: &[],
    },
    SampleItem {
        code: "DM-ETH",
        name: "Ethanol 96%",
        alias: Some("Cồn thực phẩm"),
        item_type: "SOLVENT",
        base_uom: "KG",
        is_lot_managed: true,
        // Khối lượng riêng ≈ 0,79 kg/L.
        stock_tracked: true,
        conversions: &[("L", "0.79")],
    },
    SampleItem {
        code: "BB-CHAI50",
        name: "Chai thuỷ tinh 50 mL",
        alias: None,
        item_type: "PACKAGING",
        base_uom: "PCS",
        is_lot_managed: false,
        stock_tracked: true,
        conversions: &[("THUNG", "200")],
    },
    SampleItem {
        code: "BB-TUYP100",
        name: "Tuýp nhựa 100 mL",
        alias: None,
        item_type: "PACKAGING",
        base_uom: "PCS",
        is_lot_managed: false,
        stock_tracked: true,
        conversions: &[("THUNG", "500")],
    },
    SampleItem {
        code: "BTP-SERUM",
        name: "Bán thành phẩm serum niacinamide",
        alias: Some("Bulk serum"),
        item_type: "SEMI_FINISHED",
        base_uom: "KG",
        is_lot_managed: true,
        stock_tracked: true,
        conversions: &[],
    },
    SampleItem {
        code: "TP-SERUM30",
        name: "Serum Niacinamide 30 mL",
        alias: None,
        item_type: "FINISHED_GOOD",
        base_uom: "CHAI",
        is_lot_managed: true,
        stock_tracked: true,
        conversions: &[("HOP", "1"), ("THUNG", "48")],
    },
];

struct SampleVendor {
    code: &'static str,
    name: &'static str,
    alias: Option<&'static str>,
    tax_code: Option<&'static str>,
    address: Option<&'static str>,
    phone: Option<&'static str>,
    email: Option<&'static str>,
    /// Mã hàng NCC được cung cấp (`vendor_items`).
    items: &'static [&'static str],
}

/// Tên công ty là giả. NCC-BAOBI chưa có phiếu nào → xoá thử được.
const SAMPLE_VENDORS: &[SampleVendor] = &[
    SampleVendor {
        code: "NCC-HOACHAT",
        name: "Công ty TNHH Hoá chất Minh Phát",
        alias: Some("Hoá chất Minh Phát"),
        tax_code: Some("0301234567"),
        address: Some("KCN Tân Bình, TP.HCM"),
        phone: Some("028 3812 3456"),
        email: Some("sales@minhphat.example"),
        items: &["NL-GLY", "NL-NIA", "DM-ETH"],
    },
    SampleVendor {
        code: "NCC-BAOBI",
        name: "Công ty CP Bao bì An Khang",
        alias: None,
        tax_code: Some("0309876543-001"),
        address: Some("KCN Sóng Thần, Bình Dương"),
        phone: Some("0274 3765 432"),
        email: None,
        items: &["BB-CHAI50", "BB-TUYP100"],
    },
    SampleVendor {
        code: "NCC-GLOBAL",
        name: "Global Actives Trading Pte. Ltd.",
        alias: Some("Global Actives"),
        tax_code: None,
        address: Some("Singapore"),
        phone: None,
        email: Some("orders@globalactives.example"),
        items: &["NL-NIA"],
    },
];

struct SamplePoLine {
    item: &'static str,
    uom: &'static str,
    qty: &'static str,
    price: &'static str,
    vat: &'static str,
}

struct SamplePurchaseOrder {
    vendor: &'static str,
    currency: Currency,
    exchange_rate: &'static str,
    shipping_fee: &'static str,
    notes: &'static str,
    /// Xác nhận sau khi tạo.
    confirm: bool,
    lines: &'static [SamplePoLine],
}

const SAMPLE_PURCHASE_ORDERS: &[SamplePurchaseOrder] = &[
    SamplePurchaseOrder {
        vendor: "NCC-HOACHAT",
        currency: Currency::Vnd,
        exchange_rate: "1",
        shipping_fee: "300000",
        notes: "Phiếu nháp mẫu",
        confirm: false,
        lines: &[
            SamplePoLine {
                item: "NL-GLY",
                uom: "KG",
                qty: "50",
                price: "85000",
                vat: "8",
            },
            // Ethanol mua theo lít, tồn kho theo kg (1 L = 0,79 kg).
            SamplePoLine {
                item: "DM-ETH",
                uom: "L",
                qty: "20",
                price: "32000",
                vat: "10",
            },
        ],
    },
    SamplePurchaseOrder {
        vendor: "NCC-GLOBAL",
        currency: Currency::Usd,
        exchange_rate: "25400",
        shipping_fee: "120",
        notes: "Phiếu nhập khẩu mẫu (USD)",
        confirm: true,
        lines: &[SamplePoLine {
            item: "NL-NIA",
            uom: "G",
            qty: "25000",
            price: "0.0185",
            vat: "0",
        }],
    },
];

/// Chặn chạy nhầm vào DB thật.
pub fn guard(env: AppEnv, db_url: &str, force: bool) -> Result<()> {
    if env.is_production() {
        bail!("từ chối seed dữ liệu giả khi APP_ENV=production");
    }
    let opts = PgConnectOptions::from_str(db_url).context("DATABASE_URL không hợp lệ")?;
    let host = opts.get_host();
    let is_local = matches!(host, "localhost" | "127.0.0.1" | "::1") || host.starts_with('/');
    if !is_local && !force {
        bail!("DATABASE_URL trỏ tới host `{host}` (không phải localhost) — thêm --force nếu chắc chắn");
    }
    Ok(())
}

/// Xoá sạch dữ liệu (giữ schema). TRUNCATE không kích hoạt trigger bảo vệ role / đơn vị tính
/// hệ thống; bước `system` chạy ngay sau sẽ tạo lại chúng.
pub async fn reset(pool: &PgPool) -> Result<()> {
    sqlx::query(
        r#"
        TRUNCATE notification_recipients, notifications, notification_preferences,
                 inventory_period_balances, inventory_period_events, inventory_periods,
                 stock_balances, inventory_movements,
                 stock_adjustment_lines, stock_adjustments, stock_count_lines, stock_counts,
                 stock_issue_lines, stock_issues, stock_transfer_lines, stock_transfers,
                 stock_opening_lines, stock_openings,
                 label_prints, packages,
                 goods_receipt_lines, goods_receipts, lot_status_events, lots, vendor_lots,
                 user_avatars, password_tokens, user_sessions, user_roles, role_grantable_roles,
                 role_permissions, files, users, roles, permissions, audit_logs,
                 storage_bins, warehouse_zones, locations,
                 purchase_order_lines, purchase_orders, document_number_counters,
                 item_documents, item_images, vendor_items, vendors,
                 item_uom_conversions, items, uoms
        RESTART IDENTITY CASCADE
        "#,
    )
    .execute(pool)
    .await
    .context("TRUNCATE thất bại")?;
    tracing::info!("dev: đã xoá sạch dữ liệu");
    Ok(())
}

pub async fn seed_fixtures(pool: &PgPool) -> Result<()> {
    // argon2 chậm → hash 1 lần, dùng cho mọi user.
    let password_hash = tokio::task::spawn_blocking(|| hash_password(DEV_PASSWORD))
        .await
        .context("tác vụ hash mật khẩu bị huỷ")??;

    let mut tx = pool.begin().await?;
    seed::lock(&mut tx).await?;

    let mut role_ids = Vec::with_capacity(SAMPLE_ROLES.len());
    for role in SAMPLE_ROLES {
        let id: Uuid = sqlx::query_scalar(
            r#"
            WITH ins AS (
                INSERT INTO roles (name, description)
                VALUES ($1, $2)
                ON CONFLICT ON CONSTRAINT uq_roles_name DO NOTHING
                RETURNING id
            )
            SELECT id FROM ins
            UNION ALL
            SELECT id FROM roles WHERE name = $1
            LIMIT 1
            "#,
        )
        .bind(role.name)
        .bind(role.description)
        .fetch_one(&mut *tx)
        .await?;

        let codes: Vec<String> = role.permissions.iter().map(|c| (*c).to_owned()).collect();
        sqlx::query(
            r#"
            INSERT INTO role_permissions (role_id, permission_id)
            SELECT $1, id FROM permissions WHERE code = ANY($2::text[])
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(id)
        .bind(&codes)
        .execute(&mut *tx)
        .await?;

        role_ids.push(id);
    }

    for (role, grantable) in SAMPLE_GRANTS {
        let names: Vec<String> = grantable.iter().map(|n| (*n).to_owned()).collect();
        sqlx::query(
            r#"
            INSERT INTO role_grantable_roles (role_id, grantable_role_id)
            SELECT r.id, g.id FROM roles r, roles g WHERE r.name = $1 AND g.name = ANY($2::text[])
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(role)
        .bind(&names)
        .execute(&mut *tx)
        .await?;
    }

    let mut created = 0usize;
    for i in 1..=USER_COUNT {
        let email = format!("user{i:02}@erp.local");
        let username = format!("user{i:02}");
        // Đủ các trạng thái để test nhánh lỗi của login.
        let (status, hash): (&str, Option<&str>) = match i % 10 {
            9 => ("DEACTIVATED", Some(&password_hash)),
            0 => ("PENDING_PASSWORD", None),
            _ => ("ACTIVE", Some(&password_hash)),
        };

        let user_id: Option<Uuid> = sqlx::query_scalar(
            r#"
            INSERT INTO users (email, password_hash, username, status, deactivated_at, password_changed_at)
            VALUES (
                $1, $2, $3, $4,
                CASE WHEN $4 = 'DEACTIVATED' THEN NOW() END,
                CASE WHEN $2::text IS NOT NULL THEN NOW() END
            )
            ON CONFLICT (lower(email)) WHERE deleted_at IS NULL DO NOTHING
            RETURNING id
            "#,
        )
        .bind(&email)
        .bind(hash)
        .bind(&username)
        .bind(status)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(user_id) = user_id {
            created += 1;
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            )
            .bind(user_id)
            .bind(role_ids[i % role_ids.len()])
            .execute(&mut *tx)
            .await?;
        }
    }

    let bins = seed_warehouses(&mut tx).await?;
    seed_items(&mut tx).await?;
    seed_vendors(&mut tx).await?;

    tx.commit().await?;
    // Phiếu đi qua repo (tự mở transaction) → chạy sau khi NCC / hàng hoá đã commit.
    let purchase_orders = seed_purchase_orders(pool).await?;
    tracing::info!(
        roles = SAMPLE_ROLES.len(),
        warehouses = SAMPLE_WAREHOUSES.len(),
        bins,
        items = SAMPLE_ITEMS.len(),
        vendors = SAMPLE_VENDORS.len(),
        purchase_orders,
        users_created = created,
        users_total = USER_COUNT,
        password = DEV_PASSWORD,
        "dev: đã seed dữ liệu giả (user01..user{USER_COUNT:02}@erp.local)"
    );
    Ok(())
}

/// Kho → khu vực → vị trí mẫu. Chạy lại không tạo trùng (khoá theo mã). Trả số vị trí mẫu.
async fn seed_warehouses(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<usize> {
    let mut bins = 0usize;
    for warehouse in SAMPLE_WAREHOUSES {
        let location_id: Uuid = sqlx::query_scalar(
            r#"
            WITH ins AS (
                INSERT INTO locations (code, name, address) VALUES ($1, $2, $3)
                ON CONFLICT ON CONSTRAINT uq_locations_code DO NOTHING
                RETURNING id
            )
            SELECT id FROM ins
            UNION ALL
            SELECT id FROM locations WHERE code = $1
            LIMIT 1
            "#,
        )
        .bind(warehouse.code)
        .bind(warehouse.name)
        .bind(warehouse.address)
        .fetch_one(&mut **tx)
        .await?;

        for zone in warehouse.zones {
            let zone_id: Uuid = sqlx::query_scalar(
                r#"
                WITH ins AS (
                    INSERT INTO warehouse_zones (location_id, code, name, zone_type)
                    VALUES ($1, $2, $3, $4)
                    ON CONFLICT ON CONSTRAINT uq_warehouse_zones_location_id_code DO NOTHING
                    RETURNING id
                )
                SELECT id FROM ins
                UNION ALL
                SELECT id FROM warehouse_zones WHERE location_id = $1 AND code = $2
                LIMIT 1
                "#,
            )
            .bind(location_id)
            .bind(zone.code)
            .bind(zone.name)
            .bind(zone.zone_type)
            .fetch_one(&mut **tx)
            .await?;

            for (bin_code, bin_type) in zone.bins {
                sqlx::query(
                    r#"
                    INSERT INTO storage_bins (zone_id, code, name, bin_type)
                    VALUES ($1, $2, $3, $4)
                    ON CONFLICT ON CONSTRAINT uq_storage_bins_zone_id_code DO NOTHING
                    "#,
                )
                .bind(zone_id)
                .bind(bin_code)
                .bind(format!("Kệ {bin_code}"))
                .bind(bin_type)
                .execute(&mut **tx)
                .await?;
                bins += 1;
            }
        }
    }
    Ok(bins)
}

/// Đơn vị bao bì + hàng hoá + quy đổi mẫu. Chạy lại không tạo trùng (khoá theo mã).
async fn seed_items(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
    for (code, name) in SAMPLE_PACK_UOMS {
        sqlx::query(
            "INSERT INTO uoms (code, name, dimension) VALUES ($1, $2, 'PACK') \
             ON CONFLICT ON CONSTRAINT uq_uoms_code DO NOTHING",
        )
        .bind(code)
        .bind(name)
        .execute(&mut **tx)
        .await?;
    }

    for item in SAMPLE_ITEMS {
        let base_uom_id: Uuid = sqlx::query_scalar("SELECT id FROM uoms WHERE code = $1")
            .bind(item.base_uom)
            .fetch_optional(&mut **tx)
            .await?
            .with_context(|| {
                format!(
                    "chưa có đơn vị {} — chạy `erp-seeder system` trước",
                    item.base_uom
                )
            })?;
        sqlx::query(
            r#"
            INSERT INTO items
                (code, name, alias, item_type, base_uom_id, is_lot_managed, requires_qc,
                 is_stock_tracked)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $7)
            ON CONFLICT ON CONSTRAINT uq_items_code DO NOTHING
            "#,
        )
        .bind(item.code)
        .bind(item.name)
        .bind(item.alias)
        .bind(item.item_type)
        .bind(base_uom_id)
        .bind(item.is_lot_managed)
        // Hàng có tồn kho: kiểm nhập như mặc định; không tồn kho: không kiểm nhập (CHECK).
        .bind(item.stock_tracked)
        .execute(&mut **tx)
        .await?;

        for (uom_code, factor) in item.conversions {
            sqlx::query(
                r#"
                INSERT INTO item_uom_conversions (item_id, uom_id, factor_to_base)
                SELECT i.id, u.id, $3::NUMERIC
                FROM items i, uoms u
                WHERE i.code = $1 AND u.code = $2
                ON CONFLICT DO NOTHING
                "#,
            )
            .bind(item.code)
            .bind(uom_code)
            .bind(factor)
            .execute(&mut **tx)
            .await?;
        }
    }

    // Chỉ đặt khi chưa có: chạy lại không ghi đè mức người dùng đã sửa.
    for (code, min, reorder) in SAMPLE_STOCK_LEVELS {
        sqlx::query(
            "UPDATE items SET min_stock_qty_base = $2::NUMERIC, reorder_qty_base = $3::NUMERIC \
             WHERE code = $1 AND min_stock_qty_base IS NULL AND reorder_qty_base IS NULL",
        )
        .bind(code)
        .bind(min)
        .bind(reorder)
        .execute(&mut **tx)
        .await?;
    }
    for (code, months) in SAMPLE_SHELF_LIFE {
        sqlx::query(
            "UPDATE items SET shelf_life_months = $2 WHERE code = $1 AND shelf_life_months IS NULL",
        )
        .bind(code)
        .bind(months)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Nhà cung cấp + danh sách hàng mẫu. Chạy lại không tạo trùng (khoá theo mã).
async fn seed_vendors(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
    for vendor in SAMPLE_VENDORS {
        let vendor_id: Uuid = sqlx::query_scalar(
            r#"
            WITH ins AS (
                INSERT INTO vendors (code, name, alias, tax_code, address, phone, email)
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                ON CONFLICT ON CONSTRAINT uq_vendors_code DO NOTHING
                RETURNING id
            )
            SELECT id FROM ins
            UNION ALL
            SELECT id FROM vendors WHERE code = $1
            LIMIT 1
            "#,
        )
        .bind(vendor.code)
        .bind(vendor.name)
        .bind(vendor.alias)
        .bind(vendor.tax_code)
        .bind(vendor.address)
        .bind(vendor.phone)
        .bind(vendor.email)
        .fetch_one(&mut **tx)
        .await?;

        let items: Vec<String> = vendor.items.iter().map(|c| (*c).to_owned()).collect();
        sqlx::query(
            r#"
            INSERT INTO vendor_items (vendor_id, item_id)
            SELECT $1, id FROM items WHERE code = ANY($2::text[])
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(vendor_id)
        .bind(&items)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

fn decimal(s: &str) -> Result<Decimal> {
    Decimal::from_str(s).with_context(|| format!("số mẫu không hợp lệ: {s}"))
}

async fn id_by_code(pool: &PgPool, table: &str, code: &str) -> Result<Uuid> {
    let sql = match table {
        "vendors" => "SELECT id FROM vendors WHERE code = $1",
        "items" => "SELECT id FROM items WHERE code = $1",
        "uoms" => "SELECT id FROM uoms WHERE code = $1",
        other => bail!("bảng không hỗ trợ: {other}"),
    };
    sqlx::query_scalar(sql)
        .bind(code)
        .fetch_optional(pool)
        .await?
        .with_context(|| format!("thiếu {table}.{code}"))
}

/// Phiếu mua hàng mẫu, tạo qua repo (cùng luật với API: số phiếu, hệ số, kiểm tra danh sách hàng
/// của NCC). Chỉ chạy khi chưa có phiếu nào; người lập user01, người duyệt user02.
async fn seed_purchase_orders(pool: &PgPool) -> Result<usize> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM purchase_orders)")
        .fetch_one(pool)
        .await?;
    if exists {
        return Ok(0);
    }
    let user = |email: &'static str| async move {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE email = $1")
            .bind(email)
            .fetch_optional(pool)
            .await?
            .with_context(|| format!("thiếu user {email}"))
    };
    let creator = user("user01@erp.local").await?;
    let approver = user("user02@erp.local").await?;

    let repo = PgPurchaseOrderRepo::new(pool.clone());
    for sample in SAMPLE_PURCHASE_ORDERS {
        let mut lines = Vec::with_capacity(sample.lines.len());
        for line in sample.lines {
            lines.push(NewPoLine {
                item_id: id_by_code(pool, "items", line.item).await?,
                uom_id: id_by_code(pool, "uoms", line.uom).await?,
                ordered_qty: decimal(line.qty)?,
                unit_price: decimal(line.price)?,
                vat_rate_pct: decimal(line.vat)?,
                notes: None,
            });
        }
        let order = NewPurchaseOrder {
            vendor_id: id_by_code(pool, "vendors", sample.vendor).await?,
            order_date: None,
            expected_delivery_date: None,
            currency: sample.currency,
            exchange_rate: decimal(sample.exchange_rate)?,
            shipping_fee: decimal(sample.shipping_fee)?,
            discount_amount: Decimal::ZERO,
            notes: Some(sample.notes.to_owned()),
            created_by: creator,
            lines,
        };
        let PoWrite::Done(detail) = repo.create(order, &creator.to_string()).await? else {
            bail!("không tạo được phiếu mẫu của {}", sample.vendor);
        };
        if sample.confirm {
            let confirmed = repo
                .confirm(detail.order.id, approver, &approver.to_string())
                .await?;
            if !matches!(confirmed, PoWrite::Done(_)) {
                bail!("không xác nhận được phiếu mẫu {}", detail.order.po_number);
            }
        }
    }
    Ok(SAMPLE_PURCHASE_ORDERS.len())
}
