use std::{
    io::{Cursor, Read},
    net::{Ipv6Addr, SocketAddr},
};

use application::security::password::hash_password;
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{HeaderMap, Method, Request, StatusCode, header},
    routing::get,
};
use calamine::{Data, Reader, Xlsx};
use domain::permissions::codes;
use erp_api::{router::create_routes, state::AppState};
use infrastructure::seed::system::sync_system;
use serde_json::{Value, json};
use shared::config::AppConfig;
use sqlx::PgPool;
use tokio::sync::watch;
use tower::ServiceExt;
use uuid::Uuid;
use zip::ZipArchive;

const PASSWORD: &str = "Mat-khau-thu@1";

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
    bytes: Vec<u8>,
}

impl Reply {
    fn header(&self, name: header::HeaderName) -> &str {
        self.headers[name].to_str().unwrap()
    }

    fn cookies(&self) -> Vec<String> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_owned())
            .collect()
    }

    fn cookie_header(&self) -> String {
        self.cookies()
            .iter()
            .map(|c| c.split(';').next().unwrap().to_owned())
            .collect::<Vec<_>>()
            .join("; ")
    }
}

struct Http {
    pool: PgPool,
    app: Router,
    _stop: watch::Sender<bool>,
}

fn config(storage: &str) -> AppConfig {
    let redis = std::env::var("REDIS_URL").expect("cần REDIS_URL để chạy test HTTP");
    let storage = storage.to_owned();
    AppConfig::from_lookup(&move |key| {
        let value = match key {
            "ACCESS_TOKEN_NAME" => "access_token",
            "REFRESH_TOKEN_NAME" => "refresh_token",
            "REFRESH_TOKEN_TTL_SECS" | "MAX_REFRESH_TOKEN_TTL_SECS" => "86400",
            "JWT_SECRET" => "khoa-chi-dung-trong-test-http-0123456789",
            "SESSION_CACHE_TTL_SECS" | "SESSION_DB_SYNC_SECS" => "60",
            "STORAGE_ENDPOINT" | "STORAGE_PUBLIC_BASE_URL" => return Some(storage.clone()),
            "STORAGE_ACCESS_KEY_ID" | "STORAGE_SECRET_ACCESS_KEY" => "test",
            "STORAGE_PUBLIC_BUCKET" => "erp-public",
            "DATABASE_URL" => "postgres://khong-dung",
            "REDIS_URL" => return Some(redis.clone()),
            _ => return None,
        };
        Some(value.to_owned())
    })
    .unwrap()
}

fn unique_peer() -> SocketAddr {
    SocketAddr::from((Ipv6Addr::from(Uuid::new_v4().as_u128()), 1234))
}

impl Http {
    async fn new(pool: PgPool) -> Self {
        Self::with_storage(pool, "http://localhost:9").await
    }

    async fn with_storage(pool: PgPool, storage: &str) -> Self {
        sync_system(&pool).await.unwrap();
        let (stop, rx) = watch::channel(false);
        let state = AppState::with_pool(&config(storage), pool.clone(), rx).await;
        let app = create_routes(state.clone())
            .with_state(state)
            .layer(MockConnectInfo(unique_peer()));
        Self {
            pool,
            app,
            _stop: stop,
        }
    }

    async fn user(&self, perms: &[&str]) -> String {
        let email = format!("{}@http.test", Uuid::now_v7().simple());
        let hash = hash_password(PASSWORD).unwrap();
        let user: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, username, status, password_hash, password_changed_at) \
             VALUES ($1, $1, 'ACTIVE', $2, now()) RETURNING id",
        )
        .bind(&email)
        .bind(hash)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let role: Uuid = sqlx::query_scalar(
            "INSERT INTO roles (name, status) VALUES ($1, 'ACTIVE') RETURNING id",
        )
        .bind(&email)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO role_permissions (role_id, permission_id) \
             SELECT $1, id FROM permissions WHERE code = ANY($2)",
        )
        .bind(role)
        .bind(perms)
        .execute(&self.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
            .bind(user)
            .bind(role)
            .execute(&self.pool)
            .await
            .unwrap();
        email
    }

    async fn send(&self, method: Method, path: &str, cookie: &str, body: Option<Value>) -> Reply {
        let mut req = Request::builder().method(method).uri(path);
        if !cookie.is_empty() {
            req = req.header(header::COOKIE, cookie);
        }
        let body = match body {
            Some(v) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let res = self
            .app
            .clone()
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let (parts, body) = res.into_parts();
        let bytes = to_bytes(body, 1 << 20).await.unwrap();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            bytes: bytes.to_vec(),
        }
    }

    async fn get(&self, path: &str, cookie: &str) -> Reply {
        self.send(Method::GET, path, cookie, None).await
    }

    async fn post(&self, path: &str, cookie: &str, body: Value) -> Reply {
        self.send(Method::POST, path, cookie, Some(body)).await
    }

    async fn login(&self, email: &str, password: &str) -> Reply {
        self.post(
            "/api/v1/auth/login",
            "",
            json!({
                "email": email,
                "password": password,
                "device_type": "web",
                "device_name": null,
                "app_version": "test",
            }),
        )
        .await
    }

    async fn signed_in(&self, perms: &[&str]) -> String {
        let email = self.user(perms).await;
        let res = self.login(&email, PASSWORD).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        res.cookie_header()
    }
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn health_reports_dependencies(pool: PgPool) {
    let http = Http::new(pool).await;
    assert_eq!(http.get("/health", "").await.status, StatusCode::OK);

    let ready = http.get("/health/ready", "").await;
    assert_eq!(ready.status, StatusCode::OK);
    assert_eq!(ready.body, json!({ "postgres": true, "redis": true }));

    http.pool.close().await;
    let down = http.get("/health/ready", "").await;
    assert_eq!(down.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(down.body, json!({ "postgres": false, "redis": true }));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn login_sets_httponly_cookies_and_hides_tokens(pool: PgPool) {
    let http = Http::new(pool).await;
    let email = http.user(&[]).await;

    let wrong = http.login(&email, "sai-mat-khau").await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert!(wrong.body["error"].is_string(), "{}", wrong.body);
    assert!(wrong.cookies().is_empty());

    let ok = http.login(&email, PASSWORD).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
    let cookies = ok.cookies();
    assert_eq!(cookies.len(), 2);
    assert!(cookies.iter().all(|c| c.contains("HttpOnly")));
    let refresh = cookies
        .iter()
        .find(|c| c.starts_with("refresh_token="))
        .unwrap();
    assert!(refresh.contains("Path=/api/v1/auth") && refresh.contains("SameSite=Strict"));
    assert!(ok.body.get("access_token").is_none() && ok.body.get("refresh_token").is_none());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn refresh_rotates_token_and_rejects_garbage(pool: PgPool) {
    let http = Http::new(pool).await;
    let first = http.signed_in(&[]).await;

    let rotated = http
        .send(Method::POST, "/api/v1/auth/refresh-token", &first, None)
        .await;
    assert_eq!(rotated.status, StatusCode::OK, "{}", rotated.body);
    let second = rotated.cookie_header();
    assert_ne!(first, second);
    assert_eq!(
        http.get("/api/v1/users/me", &second).await.status,
        StatusCode::OK
    );

    let garbage = http
        .send(
            Method::POST,
            "/api/v1/auth/refresh-token",
            "refresh_token=khong-phai-token",
            None,
        )
        .await;
    assert_eq!(garbage.status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn logout_ends_the_session(pool: PgPool) {
    let http = Http::new(pool).await;
    let cookie = http.signed_in(&[]).await;
    assert_eq!(
        http.get("/api/v1/users/me", &cookie).await.status,
        StatusCode::OK
    );
    let out = http
        .send(Method::POST, "/api/v1/auth/logout", &cookie, None)
        .await;
    assert!(out.status.is_success(), "{}", out.status);
    assert_eq!(
        http.get("/api/v1/users/me", &cookie).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn delivery_links_are_public_but_checked(pool: PgPool) {
    let http = Http::new(pool).await;
    let token = "0".repeat(64);
    let view = http.get(&format!("/api/v1/deliveries/{token}"), "").await;
    assert_eq!(view.status, StatusCode::NOT_FOUND);
    assert_eq!(view.body["error"], "Không tìm thấy phiếu giao hàng");
    assert_eq!(
        http.get("/api/v1/deliveries/abc", "").await.status,
        StatusCode::NOT_FOUND
    );
    let path = format!("/api/v1/deliveries/{token}/confirm");
    let problem_without_note = http
        .post(
            &path,
            "",
            json!({ "status": "PROBLEM", "receiver_name": "Lan" }),
        )
        .await;
    assert!(
        problem_without_note.status.is_client_error()
            && problem_without_note.status != StatusCode::NOT_FOUND,
        "{}",
        problem_without_note.status
    );
    let unknown = http
        .post(
            &path,
            "",
            json!({ "status": "RECEIVED", "receiver_name": "Lan" }),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn missing_session_is_401_and_missing_permission_is_403(pool: PgPool) {
    let http = Http::new(pool).await;
    for path in [
        "/api/v1/users",
        "/api/v1/vendors",
        "/api/v1/purchase-orders",
        "/api/v1/stock-counts",
        "/api/v1/boms",
        "/api/v1/vendor-invoices",
        "/api/v1/vendor-payments",
        "/api/v1/payables/summary",
        "/api/v1/payables/invoices",
        "/api/v1/notifications",
        "/api/v1/audit-logs",
        "/api/v1/audit-logs/tables",
        "/api/v1/stock/balances/export",
        "/api/v1/purchase-orders/export",
        "/api/v1/customers",
        "/api/v1/sales-orders",
        "/api/v1/customer-returns",
        "/api/v1/customer-invoices",
        "/api/v1/reports/material-receipts?month=2026-11",
        "/api/v1/reports/material-receipts/docx?month=2026-11",
        "/api/v1/reports/material-receipts/xlsx?month=2026-11",
        "/api/v1/reports/material-receipts/signers",
        "/api/v1/vendor-lots/coa-name-suggestion",
        "/api/v1/item-prices",
        "/api/v1/item-prices/export",
        "/api/v1/stock-issues/01890000-0000-7000-8000-000000000000/delivery-note",
        "/api/v1/production-plans",
        "/api/v1/production-plans/01890000-0000-7000-8000-000000000000",
        "/api/v1/production-plans/01890000-0000-7000-8000-000000000000/requirements",
        "/api/v1/production-plans/01890000-0000-7000-8000-000000000000/export",
    ] {
        let res = http.get(path, "").await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{path}");
        assert!(res.body["error"].is_string(), "{path}: {}", res.body);
    }

    let nobody = http.signed_in(&[]).await;
    let reader = http.signed_in(&[codes::VENDOR_VIEW]).await;
    assert_eq!(
        http.get("/api/v1/vendors", &nobody).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.get("/api/v1/vendors", &reader).await.status,
        StatusCode::OK
    );
    let create = http
        .post(
            "/api/v1/vendors",
            &reader,
            json!({ "code": "NCC01", "name": "Nhà cung cấp 1" }),
        )
        .await;
    assert_eq!(create.status, StatusCode::FORBIDDEN);
    assert!(create.body["error"].is_string());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn conflict_is_409_and_bad_fields_are_422(pool: PgPool) {
    let http = Http::new(pool).await;
    let cookie = http
        .signed_in(&[codes::VENDOR_VIEW, codes::VENDOR_CREATE])
        .await;
    let body = json!({ "code": "NCC01", "name": "Nhà cung cấp 1" });

    let created = http.post("/api/v1/vendors", &cookie, body.clone()).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);

    let duplicate = http.post("/api/v1/vendors", &cookie, body).await;
    assert_eq!(duplicate.status, StatusCode::CONFLICT);
    assert!(duplicate.body["error"].is_string(), "{}", duplicate.body);

    let invalid = http
        .post(
            "/api/v1/vendors",
            &cookie,
            json!({ "code": "NCC02", "name": "x".repeat(256) }),
        )
        .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        invalid.body,
        json!({ "errors": { "name": ["Tên tối đa 255 ký tự"] } })
    );

    let unknown = http
        .post(
            "/api/v1/vendors",
            &cookie,
            json!({ "code": "NCC02", "name": "A", "la": 1 }),
        )
        .await;
    assert_eq!(unknown.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(unknown.body["error"].is_string());
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn saving_over_a_newer_formula_is_409_stale(pool: PgPool) {
    let http = Http::new(pool).await;
    let cookie = http
        .signed_in(&[codes::BOM_VIEW, codes::BOM_CREATE, codes::BOM_UPDATE])
        .await;
    let mut items = Vec::new();
    for (code, item_type) in [("BTP", "SEMI_FINISHED"), ("NL", "RAW_MATERIAL")] {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, \
             requires_qc, is_stock_tracked) \
             SELECT $1, $1, $2, id, TRUE, FALSE, TRUE FROM uoms WHERE lower(code) = 'kg' \
             RETURNING id",
        )
        .bind(code)
        .bind(item_type)
        .fetch_one(&http.pool)
        .await
        .unwrap();
        items.push(id);
    }
    let created = http
        .post(
            "/api/v1/boms",
            &cookie,
            json!({
                "item_id": items[0],
                "production_type": "COMPOUNDING",
                "output_qty": "100",
                "effective_from": "2026-12-01",
                "phases": [{ "code": "A" }],
                "lines": [{ "phase_code": "A", "component_item_id": items[1], "qty": "30" }],
            }),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let path = format!("/api/v1/boms/{}", created.body["id"].as_str().unwrap());
    let revision = &created.body["revision"];

    let edit = json!({ "revision": revision, "notes": "người thứ nhất" });
    let saved = http
        .send(Method::PATCH, &path, &cookie, Some(edit.clone()))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert!(saved.body["revision"].as_i64() > revision.as_i64());

    let stale = http.send(Method::PATCH, &path, &cookie, Some(edit)).await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.body["code"], "STALE");
    assert!(stale.body["error"].is_string());

    let missing = http
        .send(Method::PATCH, &path, &cookie, Some(json!({ "notes": "x" })))
        .await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn audit_log_shows_who_changed_what(pool: PgPool) {
    let http = Http::new(pool).await;
    let clerk = http
        .signed_in(&[codes::VENDOR_CREATE, codes::VENDOR_UPDATE])
        .await;
    let created = http
        .post(
            "/api/v1/vendors",
            &clerk,
            json!({ "code": "NCC01", "name": "Nhà cung cấp 1" }),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let vendor = created.body["id"].as_str().unwrap().to_owned();

    for path in ["/api/v1/audit-logs", "/api/v1/audit-logs/tables"] {
        assert_eq!(
            http.get(path, &clerk).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }

    let auditor = http.signed_in(&[codes::AUDIT_LOG_VIEW]).await;
    let list = http
        .get(
            &format!("/api/v1/audit-logs?table_name=vendors&record_id={vendor}"),
            &auditor,
        )
        .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert_eq!(list.body["next_cursor"], Value::Null);
    let entry = &list.body["items"][0];
    assert_eq!(entry["table_label"], "Nhà cung cấp");
    assert_eq!(entry["record_label"], "NCC01 · Nhà cung cấp 1");
    assert_eq!(entry["action"], "INSERT");
    assert_eq!(entry["is_system"], false);
    assert!(entry["changed_by"]["email"].is_string());

    let detail = http
        .get(
            &format!(
                "/api/v1/audit-logs/{}?changed_at={}",
                entry["id"].as_str().unwrap(),
                entry["changed_at"].as_str().unwrap()
            ),
            &auditor,
        )
        .await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    assert_eq!(detail.body["old_data"], Value::Null);
    assert_eq!(detail.body["new_data"]["code"], "NCC01");

    let first = http.get("/api/v1/audit-logs?limit=1", &auditor).await;
    let cursor = first.body["next_cursor"].as_str().unwrap();
    let second = http
        .get(
            &format!("/api/v1/audit-logs?limit=1&cursor={cursor}"),
            &auditor,
        )
        .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.body);
    assert_ne!(first.body["items"][0]["id"], second.body["items"][0]["id"]);

    for (query, status) in [
        ("limit=101", StatusCode::UNPROCESSABLE_ENTITY),
        ("cursor=khong-phai-con-tro", StatusCode::BAD_REQUEST),
        ("changed_by=ai-do", StatusCode::BAD_REQUEST),
        (
            "from=2020-01-01&to=2026-12-01",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "from=2026-12-02&to=2026-12-01",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let res = http
            .get(&format!("/api/v1/audit-logs?{query}"), &auditor)
            .await;
        assert_eq!(res.status, status, "{query}");
    }

    let secrets = http
        .get(
            "/api/v1/audit-logs?table_name=users&action=INSERT",
            &auditor,
        )
        .await;
    let user = &secrets.body["items"][0];
    let shown = http
        .get(
            &format!(
                "/api/v1/audit-logs/{}?changed_at={}",
                user["id"].as_str().unwrap(),
                user["changed_at"].as_str().unwrap()
            ),
            &auditor,
        )
        .await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    assert!(!shown.body.to_string().contains("$argon2"));
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn purchase_orders_are_exported_with_the_filters_of_the_list(pool: PgPool) {
    let http = Http::new(pool).await;
    let nobody = http.signed_in(&[]).await;
    let buyer = http.signed_in(&[codes::PURCHASE_ORDER_VIEW]).await;
    for path in [
        "/api/v1/purchase-orders/export",
        "/api/v1/stock/balances/export",
        "/api/v1/stock/movements/export",
        "/api/v1/stock/summary/export?from=2026-12-01&to=2026-12-17",
    ] {
        assert_eq!(
            http.get(path, &nobody).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }

    let vendor: Uuid =
        sqlx::query_scalar("INSERT INTO vendors (code, name) VALUES ('V1', '=1+1') RETURNING id")
            .fetch_one(&http.pool)
            .await
            .unwrap();
    let insert_orders = async |prefix: &str, count: i32| {
        let mut tx = http.pool.begin().await.unwrap();
        sqlx::query("SET LOCAL session_replication_role = replica")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO purchase_orders (po_number, vendor_id, order_date, created_by) \
             SELECT $1 || lpad(n::TEXT, 6, '0'), $2, '2026-12-17', \
                    (SELECT id FROM users LIMIT 1) \
             FROM generate_series(1, $3) n",
        )
        .bind(prefix)
        .bind(vendor)
        .bind(count)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    };
    insert_orders("A", 3).await;
    insert_orders("B", 2).await;

    let file = http
        .get("/api/v1/purchase-orders/export?q=A0&page=2", &buyer)
        .await;
    assert_eq!(file.status, StatusCode::OK, "{}", file.body);
    assert_eq!(
        file.header(header::CONTENT_TYPE),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    let disposition = file.header(header::CONTENT_DISPOSITION);
    assert!(
        disposition.starts_with("attachment") && disposition.contains("don-mua-hang_"),
        "{disposition}"
    );
    let mut book: Xlsx<_> = Xlsx::new(Cursor::new(file.bytes)).unwrap();
    let sheet = book.worksheet_range("Đơn mua hàng").unwrap();
    assert_eq!(sheet.height(), 4);
    let mut numbers: Vec<String> = (1..4)
        .map(|row| sheet.get_value((row, 0)).unwrap().to_string())
        .collect();
    numbers.sort();
    assert_eq!(numbers, ["A000001", "A000002", "A000003"]);
    assert_eq!(
        sheet.get_value((1, 3)),
        Some(&Data::String("=1+1".to_owned()))
    );

    insert_orders("C", 50_001).await;
    let too_many = http
        .get("/api/v1/purchase-orders/export?q=C0", &buyer)
        .await;
    assert_eq!(too_many.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        too_many.body["error"]
            .as_str()
            .unwrap()
            .contains("thu hẹp bộ lọc"),
        "{}",
        too_many.body
    );
}

async fn exported(http: &Http, path: &str, cookie: &str) -> Vec<u8> {
    let res = http.get(path, cookie).await;
    assert_eq!(res.status, StatusCode::OK, "{path}: {}", res.body);
    res.bytes
}

fn sheet_column(file: &[u8], sheet: &str, title: &str) -> Vec<String> {
    let mut book: Xlsx<_> = Xlsx::new(Cursor::new(file)).unwrap();
    let range = book.worksheet_range(sheet).unwrap();
    let mut rows = range.rows();
    let at = rows
        .next()
        .unwrap()
        .iter()
        .position(|c| *c == *title)
        .unwrap();
    rows.map(|r| r[at].to_string()).collect()
}

async fn insert_id(pool: &PgPool, sql: &'static str, parent: Uuid) -> Uuid {
    sqlx::query_scalar(sql)
        .bind(parent)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn created(http: &Http, path: &str, cookie: &str, body: Value) -> Value {
    let res = http.post(path, cookie, body).await;
    assert_eq!(res.status, StatusCode::CREATED, "{path}: {}", res.body);
    res.body
}

async fn acted(http: &Http, path: &str, cookie: &str, body: Option<Value>) -> Value {
    let res = http.send(Method::POST, path, cookie, body).await;
    assert_eq!(res.status, StatusCode::OK, "{path}: {}", res.body);
    res.body
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn selling_returning_and_recalling_over_http(pool: PgPool) {
    let http = Http::new(pool).await;
    let kg: Uuid = sqlx::query_scalar("SELECT id FROM uoms WHERE code = 'KG'")
        .fetch_one(&http.pool)
        .await
        .unwrap();
    let item = insert_id(
        &http.pool,
        "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc) \
         VALUES ('SERUM', 'Serum', 'RAW_MATERIAL', $1, FALSE, FALSE) RETURNING id",
        kg,
    )
    .await;
    let location: Uuid =
        sqlx::query_scalar("INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id")
            .fetch_one(&http.pool)
            .await
            .unwrap();
    let zone = insert_id(
        &http.pool,
        "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
         VALUES ($1, 'NL', 'NL', 'RAW_MATERIAL') RETURNING id",
        location,
    )
    .await;
    let shelf = insert_id(
        &http.pool,
        "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
         VALUES ($1, 'A01', 'A01', 'PRESERVATION') RETURNING id",
        zone,
    )
    .await;
    let back = insert_id(
        &http.pool,
        "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
         VALUES ($1, 'R01', 'R01', 'RETURNS') RETURNING id",
        zone,
    )
    .await;

    let sales = http
        .signed_in(&[
            codes::CUSTOMER_VIEW,
            codes::CUSTOMER_CREATE,
            codes::SALES_ORDER_VIEW,
            codes::SALES_ORDER_CREATE,
            codes::SALES_ORDER_UPDATE,
            codes::SALES_ORDER_CONFIRM,
        ])
        .await;
    let keeper = http
        .signed_in(&[
            codes::STOCK_VIEW,
            codes::STOCK_OPENING_CREATE,
            codes::STOCK_OPENING_POST,
            codes::STOCK_ISSUE_VIEW,
            codes::STOCK_ISSUE_CREATE,
            codes::STOCK_ISSUE_POST,
            codes::CUSTOMER_RETURN_VIEW,
            codes::CUSTOMER_RETURN_CREATE,
            codes::CUSTOMER_RETURN_UPDATE,
            codes::CUSTOMER_RETURN_POST,
        ])
        .await;
    let qc = http.signed_in(&[codes::LOT_QC, codes::STOCK_VIEW]).await;

    let opening = created(
        &http,
        "/api/v1/stock-openings",
        &keeper,
        json!({ "lines": [{
            "item_id": item, "storage_bin_id": shelf, "uom_id": kg,
            "qty": "100", "unit_cost_vnd": "10000",
        }] }),
    )
    .await;
    let path = format!(
        "/api/v1/stock-openings/{}/post",
        opening["id"].as_str().unwrap()
    );
    acted(&http, &path, &keeper, None).await;

    let customer_body = json!({ "code": "KH01", "name": "Khách 01", "phone": "0909" });
    let refused = http
        .post("/api/v1/customers", &keeper, customer_body.clone())
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let customer = created(&http, "/api/v1/customers", &sales, customer_body.clone()).await;
    let duplicate = http.post("/api/v1/customers", &sales, customer_body).await;
    assert_eq!(duplicate.status, StatusCode::CONFLICT);

    let order = created(
        &http,
        "/api/v1/sales-orders",
        &sales,
        json!({
            "customer_id": customer["id"],
            "lines": [{
                "item_id": item, "uom_id": kg, "ordered_qty": "10",
                "unit_price": "50000", "vat_rate_pct": "10",
            }],
        }),
    )
    .await;
    let order_path = format!("/api/v1/sales-orders/{}", order["id"].as_str().unwrap());
    let edit = json!({ "revision": order["revision"], "notes": "giao buổi sáng" });
    let saved = http
        .send(Method::PATCH, &order_path, &sales, Some(edit.clone()))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let confirm = format!("{order_path}/confirm");
    for stale in [
        http.send(Method::PATCH, &order_path, &sales, Some(edit))
            .await,
        http.post(&confirm, &sales, json!({ "revision": order["revision"] }))
            .await,
    ] {
        assert_eq!(stale.status, StatusCode::CONFLICT);
        assert_eq!(stale.body["code"], "STALE");
    }
    let confirmed = acted(
        &http,
        &confirm,
        &sales,
        Some(json!({ "revision": saved.body["revision"] })),
    )
    .await;
    assert_eq!(confirmed["status"], "CONFIRMED");

    let issue = created(
        &http,
        "/api/v1/stock-issues",
        &keeper,
        json!({
            "issue_type": "SALE",
            "sales_order_id": order["id"],
            "lines": [{
                "item_id": item, "qty": "10",
                "sales_order_line_id": confirmed["lines"][0]["id"],
            }],
        }),
    )
    .await;
    let issue_id = issue["id"].as_str().unwrap();
    let posted = acted(
        &http,
        &format!("/api/v1/stock-issues/{issue_id}/post"),
        &keeper,
        None,
    )
    .await;
    let lot = posted["lines"][0]["lot"]["id"].as_str().unwrap();
    let delivered = http.get(&order_path, &sales).await;
    assert_eq!(delivered.body["status"], "DELIVERED");
    let file = exported(
        &http,
        "/api/v1/sales-orders/export?status=DELIVERED",
        &sales,
    )
    .await;
    assert_eq!(
        sheet_column(&file, "Đơn bán hàng", "Số đơn"),
        [order["so_number"].as_str().unwrap()]
    );
    assert_eq!(sheet_column(&file, "Đơn bán hàng", "Tổng tiền"), ["550000"]);
    assert_eq!(
        http.get("/api/v1/sales-orders/export", &qc).await.status,
        StatusCode::FORBIDDEN
    );

    let returnable = http
        .get(
            &format!("/api/v1/customer-returns/returnable?issue_id={issue_id}"),
            &keeper,
        )
        .await;
    assert_eq!(returnable.status, StatusCode::OK, "{}", returnable.body);
    let ret_body = |qty: &str, reason: &str| {
        json!({
            "issue_id": issue_id,
            "reason": reason,
            "lines": [{
                "issue_line_id": posted["lines"][0]["id"], "storage_bin_id": back, "qty": qty,
            }],
        })
    };
    for (qty, reason) in [("11", "Móp hộp"), ("0", "Móp hộp"), ("1", "  ")] {
        let res = http
            .post("/api/v1/customer-returns", &keeper, ret_body(qty, reason))
            .await;
        assert!(res.status.is_client_error(), "{qty}: {}", res.body);
        assert!(res.body["error"].is_string(), "{}", res.body);
    }
    let ret = created(
        &http,
        "/api/v1/customer-returns",
        &keeper,
        ret_body("4", "Móp hộp"),
    )
    .await;
    let ret_path = format!("/api/v1/customer-returns/{}", ret["id"].as_str().unwrap());
    let edited = http
        .send(
            Method::PATCH,
            &ret_path,
            &keeper,
            Some(json!({ "revision": ret["revision"], "reason": "Móp hộp, rách tem" })),
        )
        .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    let post_path = format!("{ret_path}/post");
    let stale = http
        .post(&post_path, &keeper, json!({ "revision": ret["revision"] }))
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.body["code"], "STALE");
    let ret = acted(
        &http,
        &post_path,
        &keeper,
        Some(json!({ "revision": edited.body["revision"] })),
    )
    .await;
    assert_eq!(ret["qc_pending_count"], 1);

    let decision = format!(
        "{ret_path}/lines/{}/decision",
        ret["lines"][0]["id"].as_str().unwrap()
    );
    let accept = json!({ "decision": "ACCEPTED" });
    let refused = http.post(&decision, &keeper, accept.clone()).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let silent = http
        .post(&decision, &qc, json!({ "decision": "REJECTED" }))
        .await;
    assert_eq!(
        silent.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        silent.body
    );
    let accepted = acted(&http, &decision, &qc, Some(accept.clone())).await;
    assert_eq!(accepted["lines"][0]["decision"], "ACCEPTED");
    let again = http.post(&decision, &qc, accept).await;
    assert_eq!(again.status, StatusCode::CONFLICT);

    let recall = http
        .get(&format!("/api/v1/lots/{lot}/recall"), &keeper)
        .await;
    assert_eq!(recall.status, StatusCode::OK, "{}", recall.body);
    let row = &recall.body["customers"][0];
    assert_eq!(row["name"], "Khách 01");
    assert_eq!(row["phone"], "0909");
    assert_eq!(row["outstanding_qty_base"], "6");
    assert_eq!(
        http.get(&format!("/api/v1/lots/{lot}/recall"), &sales)
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    let accountant = http
        .signed_in(&[
            codes::CUSTOMER_INVOICE_VIEW,
            codes::CUSTOMER_INVOICE_CREATE,
            codes::CUSTOMER_INVOICE_UPDATE,
            codes::CUSTOMER_INVOICE_DELETE,
            codes::CUSTOMER_INVOICE_POST,
        ])
        .await;
    let money = |v: &Value| v.as_str().unwrap().parse::<f64>().unwrap();
    assert_eq!(
        http.get("/api/v1/customer-invoices", &keeper).await.status,
        StatusCode::FORBIDDEN
    );
    let customer_id = customer["id"].as_str().unwrap();
    let invoiceable = http
        .get(
            &format!("/api/v1/customer-invoices/invoiceable?customer_id={customer_id}"),
            &accountant,
        )
        .await;
    assert_eq!(invoiceable.status, StatusCode::OK, "{}", invoiceable.body);
    assert_eq!(money(&invoiceable.body["items"][0]["remaining_qty"]), 10.0);
    let invoice_body = json!({
        "kind": "INVOICE", "customer_id": customer_id, "invoice_date": "2026-01-15",
        "series": "1C26TAA", "number": "0000001", "issue_ids": [issue_id],
    });
    let invoice = created(
        &http,
        "/api/v1/customer-invoices",
        &accountant,
        invoice_body,
    )
    .await;
    assert_eq!(money(&invoice["total_amount"]), 550000.0);
    assert_eq!(
        invoice["lines"][0]["sales_order"]["so_number"],
        order["so_number"]
    );
    let duplicate = http
        .post(
            "/api/v1/customer-invoices",
            &accountant,
            json!({
                "kind": "INVOICE", "customer_id": customer_id, "invoice_date": "2026-01-15",
                "series": "1C26TAA", "number": "0000001",
            }),
        )
        .await;
    assert_eq!(duplicate.status, StatusCode::CONFLICT, "{}", duplicate.body);
    let invoice_path = format!(
        "/api/v1/customer-invoices/{}",
        invoice["id"].as_str().unwrap()
    );
    let invoice = acted(
        &http,
        &format!("{invoice_path}/post"),
        &accountant,
        Some(json!({ "revision": invoice["revision"] })),
    )
    .await;
    assert_eq!(invoice["status"], "POSTED");
    assert_eq!(invoice["payment_status"], "UNPAID");

    let creditable = http
        .get(
            &format!(
                "/api/v1/customer-invoices/creditable?invoice_id={}",
                invoice["id"].as_str().unwrap()
            ),
            &accountant,
        )
        .await;
    assert_eq!(creditable.status, StatusCode::OK, "{}", creditable.body);
    assert_eq!(money(&creditable.body[0]["remaining_qty"]), 4.0);
    let credit = created(
        &http,
        "/api/v1/customer-invoices",
        &accountant,
        json!({
            "kind": "CREDIT_NOTE", "customer_id": customer_id, "invoice_date": "2026-01-20",
            "original_invoice_id": invoice["id"], "series": "1C26TAA", "number": "0000002",
            "return_ids": [ret["id"]],
        }),
    )
    .await;
    assert_eq!(money(&credit["total_amount"]), 220000.0);
    let credit_path = format!(
        "/api/v1/customer-invoices/{}",
        credit["id"].as_str().unwrap()
    );
    let credit = acted(
        &http,
        &format!("{credit_path}/post"),
        &accountant,
        Some(json!({ "revision": credit["revision"] })),
    )
    .await;
    assert_eq!(money(&credit["applied_amount"]), 220000.0);
    let original = http.get(&invoice_path, &accountant).await;
    assert_eq!(money(&original.body["outstanding_amount"]), 330000.0);
    assert_eq!(original.body["payment_status"], "PARTIAL");
    assert_eq!(
        original.body["settlements"][0]["source_kind"],
        "CREDIT_NOTE"
    );
    let blocked = http
        .post(
            &format!("{invoice_path}/cancel"),
            &accountant,
            json!({ "reason": "Lập sai" }),
        )
        .await;
    assert_eq!(blocked.status, StatusCode::CONFLICT, "{}", blocked.body);
    let file = exported(
        &http,
        "/api/v1/customer-invoices/export?kind=INVOICE",
        &accountant,
    )
    .await;
    assert_eq!(
        sheet_column(&file, "Hoá đơn bán", "Số hoá đơn"),
        ["0000001"]
    );
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn paying_a_vendor_over_http(pool: PgPool) {
    let http = Http::new(pool).await;
    let accountant = http
        .signed_in(&[
            codes::VENDOR_INVOICE_VIEW,
            codes::VENDOR_PAYMENT_VIEW,
            codes::VENDOR_PAYMENT_CREATE,
            codes::VENDOR_PAYMENT_UPDATE,
            codes::VENDOR_PAYMENT_APPROVE,
        ])
        .await;
    let chief = http
        .signed_in(&[codes::VENDOR_PAYMENT_VIEW, codes::VENDOR_PAYMENT_APPROVE])
        .await;
    let vendor: Uuid =
        sqlx::query_scalar("INSERT INTO vendors (code, name) VALUES ('V1', 'NCC 1') RETURNING id")
            .fetch_one(&http.pool)
            .await
            .unwrap();
    let invoice: Uuid = sqlx::query_scalar(
        "INSERT INTO vendor_invoices (invoice_number, vendor_id, number, invoice_date, due_date, \
         subtotal, status, match_status, created_by, submitted_at, submitted_by, posted_at, \
         posted_by) \
         SELECT 'VI2612-0001', $1, '0001', DATE '2026-01-02', DATE '2026-02-01', 1000, 'POSTED', \
                'MATCHED', u.id, now(), u.id, now(), u.id FROM users u LIMIT 1 RETURNING id",
    )
    .bind(vendor)
    .fetch_one(&http.pool)
    .await
    .unwrap();

    let body = json!({
        "vendor_id": vendor, "payment_date": "2026-01-10", "method": "CASH", "amount": "800",
        "allocations": [{ "invoice_id": invoice, "amount": "600" }],
    });
    let refused = http
        .post("/api/v1/vendor-payments", &chief, body.clone())
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let mut over = body.clone();
    over["amount"] = json!("5000");
    over["allocations"][0]["amount"] = json!("1001");
    let over = http
        .post("/api/v1/vendor-payments", &accountant, over)
        .await;
    assert_eq!(over.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(over.body["error"].as_str().unwrap().contains("VI2612-0001"));

    let draft = http
        .post("/api/v1/vendor-payments", &accountant, body)
        .await;
    assert_eq!(draft.status, StatusCode::CREATED, "{}", draft.body);
    assert_eq!(draft.body["unallocated_amount"], "200");
    let path = format!(
        "/api/v1/vendor-payments/{}",
        draft.body["id"].as_str().unwrap()
    );
    let edit = json!({ "revision": draft.body["revision"], "reference_no": "PC-01" });
    let saved = http
        .send(Method::PATCH, &path, &accountant, Some(edit.clone()))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let stale = http
        .send(Method::PATCH, &path, &accountant, Some(edit))
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.body["code"], "STALE");

    let sent = http
        .post(
            &format!("{path}/submit"),
            &accountant,
            json!({ "revision": saved.body["revision"] }),
        )
        .await;
    assert_eq!(sent.body["status"], "PENDING_APPROVAL", "{}", sent.body);
    let seen = json!({ "revision": sent.body["revision"] });
    let own = http
        .post(&format!("{path}/approve"), &accountant, seen.clone())
        .await;
    assert_eq!(own.status, StatusCode::FORBIDDEN);
    let posted = http.post(&format!("{path}/approve"), &chief, seen).await;
    assert_eq!(posted.status, StatusCode::OK, "{}", posted.body);
    assert_eq!(posted.body["status"], "POSTED");

    let found = http
        .get(&format!("/api/v1/vendor-invoices/{invoice}"), &accountant)
        .await;
    assert_eq!(found.body["paid_amount"], "600", "{}", found.body);
    assert_eq!(found.body["outstanding_amount"], "400");
    assert_eq!(found.body["payment_status"], "PARTIAL");
    let summary = http
        .get("/api/v1/payables/summary?as_of=2026-02-11", &chief)
        .await;
    assert_eq!(summary.status, StatusCode::OK, "{}", summary.body);
    assert_eq!(summary.body["items"][0]["overdue_1_30"], "400");
    assert_eq!(summary.body["totals"][0]["advance"], "200");
    assert_eq!(summary.body["totals"][0]["net"], "200");
    let open = http
        .get("/api/v1/payables/invoices?overdue=true", &chief)
        .await;
    assert_eq!(open.body["items"][0]["outstanding_amount"], "400");

    let file = exported(
        &http,
        "/api/v1/payables/summary/export?as_of=2026-02-11",
        &chief,
    )
    .await;
    assert_eq!(
        sheet_column(&file, "Công nợ theo NCC", "Quá 1–30 ngày"),
        ["400"]
    );
    assert_eq!(sheet_column(&file, "Tổng hợp", "Còn phải trả"), ["200"]);
    let file = exported(
        &http,
        "/api/v1/payables/invoices/export?overdue=true",
        &chief,
    )
    .await;
    assert_eq!(
        sheet_column(&file, "Hoá đơn còn nợ", "Số nội bộ"),
        ["VI2612-0001"]
    );
    assert_eq!(sheet_column(&file, "Hoá đơn còn nợ", "Còn nợ"), ["400"]);

    let silent = http
        .post(&format!("{path}/cancel"), &chief, json!({ "reason": " " }))
        .await;
    assert_eq!(silent.status, StatusCode::UNPROCESSABLE_ENTITY);
    let cancelled = http
        .post(
            &format!("{path}/cancel"),
            &chief,
            json!({ "reason": "Chi nhầm" }),
        )
        .await;
    assert_eq!(cancelled.body["status"], "CANCELLED", "{}", cancelled.body);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn reporting_received_materials_over_http(pool: PgPool) {
    let http = Http::new(pool).await;
    let keeper = http
        .signed_in(&[
            codes::GOODS_RECEIPT_VIEW,
            codes::GOODS_RECEIPT_CREATE,
            codes::GOODS_RECEIPT_POST,
            codes::STOCK_VIEW,
            codes::LOT_UPDATE,
        ])
        .await;
    let reader = http.signed_in(&[codes::GOODS_RECEIPT_VIEW]).await;
    let kg: Uuid = sqlx::query_scalar("SELECT id FROM uoms WHERE code = 'KG'")
        .fetch_one(&http.pool)
        .await
        .unwrap();
    let item = insert_id(
        &http.pool,
        "INSERT INTO items (code, name, item_type, base_uom_id, is_lot_managed, requires_qc, \
         is_stock_tracked) VALUES ('GLY', 'Glycerin', 'RAW_MATERIAL', $1, TRUE, TRUE, TRUE) \
         RETURNING id",
        kg,
    )
    .await;
    let vendor: Uuid = sqlx::query_scalar(
        "INSERT INTO vendors (code, name) VALUES ('V1', 'Jebsen & Jessen VN') RETURNING id",
    )
    .fetch_one(&http.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO vendor_items (vendor_id, item_id) VALUES ($1, $2)")
        .bind(vendor)
        .bind(item)
        .execute(&http.pool)
        .await
        .unwrap();
    let location: Uuid =
        sqlx::query_scalar("INSERT INTO locations (code, name) VALUES ('K1', 'K1') RETURNING id")
            .fetch_one(&http.pool)
            .await
            .unwrap();
    let zone = insert_id(
        &http.pool,
        "INSERT INTO warehouse_zones (location_id, code, name, zone_type) \
         VALUES ($1, 'NL', 'NL', 'RAW_MATERIAL') RETURNING id",
        location,
    )
    .await;
    let bin = insert_id(
        &http.pool,
        "INSERT INTO storage_bins (zone_id, code, name, bin_type) \
         VALUES ($1, 'TT', 'TT', 'TEMPORARY') RETURNING id",
        zone,
    )
    .await;

    let report = "/api/v1/reports/material-receipts";
    let month = format!("{report}?month=2026-11");
    let empty = http.get(&month, &reader).await;
    assert_eq!(empty.status, StatusCode::OK, "{}", empty.body);
    assert_eq!(empty.body["rows"], json!([]));
    for kind in ["docx", "xlsx"] {
        let res = http
            .get(&format!("{report}/{kind}?month=2026-11"), &reader)
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
        let message = res.body["error"].as_str().unwrap();
        assert!(message.contains("11/2026"), "{message}");
    }
    for bad in ["", "?month=2026-13", "?month=2026-11&q=1"] {
        let res = http.get(&format!("{report}{bad}"), &reader).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{bad}: {}", res.body);
    }

    let receive = async |coa_name: Value| {
        let draft = created(
            &http,
            "/api/v1/goods-receipts",
            &keeper,
            json!({
                "source_type": "DIRECT", "vendor_id": vendor,
                "received_at": "2026-11-02T03:00:00Z",
                "invoice_no": "HD-1", "invoice_date": "2026-11-02",
                "lines": [{
                    "item_id": item, "uom_id": kg, "received_qty": "190.5",
                    "storage_bin_id": bin, "unit_cost": "1000",
                    "new_vendor_lot": {
                        "vendor_lot_code": "13600429", "coa_name": coa_name,
                        "manufacturer": "Giga <Fine>", "expiry_date": "2031-03",
                    },
                }],
            }),
        )
        .await;
        let path = format!(
            "/api/v1/goods-receipts/{}/post",
            draft["id"].as_str().unwrap()
        );
        acted(&http, &path, &keeper, None).await
    };
    let receipt = receive(json!("  Ziga White  ")).await;
    receive(json!("Tên khác")).await;

    let found = http.get(&month, &reader).await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    assert_eq!(found.body["month"], "2026-11");
    let rows = found.body["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["name"] == "Ziga White"));
    let row = &rows[0];
    let lot_id = row["vendor_lot_id"].as_str().unwrap().to_owned();
    assert_eq!(row["line_no"], 1);
    assert_eq!(row["receipt"]["id"], receipt["id"]);
    assert_eq!(row["receipt"]["gr_number"], receipt["gr_number"]);
    assert_eq!(row["received_on"], "2026-11-02");
    assert_eq!(row["name_source"], "COA");
    assert_eq!(row["item"]["code"], "GLY");
    assert!(row["lot"]["lot_code"].is_string());
    assert_eq!(row["vendor_name"], "Jebsen & Jessen VN");
    assert_eq!(row["manufacturer"], "Giga <Fine>");
    assert_eq!(row["uom_code"], "KG");
    assert_eq!(row["vendor_lot_code"], "13600429");
    assert_eq!(row["expiry_date"], "2031-03");
    assert_eq!(row["qty"], "190.5");
    assert_eq!(row["qc_result"], Value::Null);

    let signers = format!("{report}/signers");
    let blank = json!([
        { "position": 1, "title": "Kế Toán", "name": "" },
        { "position": 2, "title": "Bộ Phận Kho", "name": "" },
        { "position": 3, "title": "P.Chất lượng", "name": "" },
        { "position": 4, "title": "Giám Đốc", "name": "" },
    ]);
    assert_eq!(found.body["signers"], blank);
    assert_eq!(
        http.get(&signers, &reader).await.body,
        json!({ "signers": blank, "updated_by": null, "updated_at": null })
    );
    let names = json!({ "names": ["Nguyễn Văn A", "", "  Lê   C ", "Phạm D"] });
    let put = async |cookie: &str, body: Value| {
        http.send(Method::PUT, &signers, cookie, Some(body)).await
    };
    assert_eq!(
        put(&reader, names.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    for bad in [
        json!({ "names": ["A", "B", "C"] }),
        json!({ "names": ["A", "B", "C", "D", "E"] }),
        json!({ "names": ["A", "B", "C", "D".repeat(101)] }),
    ] {
        assert_eq!(
            put(&keeper, bad).await.status,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    let saved = put(&keeper, names).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert_eq!(
        saved.body["signers"],
        json!([
            { "position": 1, "title": "Kế Toán", "name": "Nguyễn Văn A" },
            { "position": 2, "title": "Bộ Phận Kho", "name": "" },
            { "position": 3, "title": "P.Chất lượng", "name": "Lê C" },
            { "position": 4, "title": "Giám Đốc", "name": "Phạm D" },
        ])
    );
    assert!(saved.body["updated_by"]["id"].is_string() && saved.body["updated_at"].is_string());
    assert_eq!(http.get(&signers, &reader).await.body, saved.body);

    let word = http
        .get(&format!("{report}/docx?month=2026-11"), &reader)
        .await;
    assert_eq!(word.status, StatusCode::OK, "{}", word.body);
    assert_eq!(
        word.header(header::CONTENT_TYPE),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    let disposition = word.header(header::CONTENT_DISPOSITION);
    assert!(
        disposition.starts_with("attachment")
            && disposition.contains("bang-kiem-nhap-nguyen-lieu_2026-11.docx"),
        "{disposition}"
    );
    let mut document = String::new();
    ZipArchive::new(Cursor::new(&word.bytes))
        .unwrap()
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut document)
        .unwrap();
    for text in [
        "Ziga White",
        "Jebsen &amp; Jessen VN",
        "Giga &lt;Fine&gt;",
        "03/2031",
        "190,5",
        "11/2026",
        "Nguyễn Văn A",
        "P.Chất lượng",
    ] {
        assert!(document.contains(text), "{text}");
    }
    let path = format!("{report}/xlsx?month=2026-11");
    let file = exported(&http, &path, &reader).await;
    let sheet = "Kiểm nhập nguyên liệu";
    assert_eq!(
        sheet_column(&file, sheet, "Tên nguyên liệu"),
        ["Ziga White"; 2]
    );
    assert_eq!(sheet_column(&file, sheet, "Số lượng"), ["190.5"; 2]);

    let suggest =
        format!("/api/v1/vendor-lots/coa-name-suggestion?item_id={item}&vendor_id={vendor}");
    assert_eq!(
        http.get(&suggest, &reader).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.get(&suggest, &keeper).await.body,
        json!({ "coa_name": "Ziga White" })
    );
    let lot = format!("/api/v1/vendor-lots/{lot_id}");
    let patch = async |body: Value| {
        let res = http.send(Method::PATCH, &lot, &keeper, Some(body)).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        res.body["coa_name"].clone()
    };
    assert_eq!(patch(json!({ "notes": "x" })).await, "Ziga White");
    assert_eq!(patch(json!({ "coa_name": "Ziga VC" })).await, "Ziga VC");
    assert_eq!(patch(json!({ "coa_name": "" })).await, Value::Null);
    assert_eq!(http.get(&lot, &keeper).await.body["coa_name"], Value::Null);
    assert_eq!(
        http.get(&suggest, &keeper).await.body,
        json!({ "coa_name": null })
    );
    let found = http.get(&month, &reader).await;
    assert_eq!(found.body["rows"][0]["name"], "Glycerin");
    assert_eq!(found.body["rows"][0]["name_source"], "ITEM");
}

async fn object_store() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/erp-private/hoa-don.pdf", get(async || "%PDF hoá đơn"))
        .route("/erp-private/coa.pdf", get(async || "%PDF coa"));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn batch_dossier_is_downloaded_as_one_zip(pool: PgPool) {
    let http = Http::with_storage(pool, &object_store().await).await;
    http.user(&[]).await;
    let order = Uuid::now_v7();
    let mut tx = http.pool.begin().await.unwrap();
    for statement in [
        "SET LOCAL session_replication_role = replica",
        "CREATE TEMP TABLE ref ON COMMIT DROP AS SELECT u.id AS usr, k.id AS kg, \
             uuidv7() AS raw, uuidv7() AS semi, uuidv7() AS bom, uuidv7() AS vl, uuidv7() AS lot, \
             uuidv7() AS gr, uuidv7() AS issue, uuidv7() AS line, uuidv7() AS bin \
         FROM (SELECT id FROM users LIMIT 1) u, uoms k WHERE k.code = 'KG'",
        "INSERT INTO items (id, code, name, item_type, base_uom_id) \
         SELECT raw, 'NIA', 'Niacinamide', 'RAW_MATERIAL', kg FROM ref \
         UNION ALL SELECT semi, 'BTP', 'Nền serum', 'SEMI_FINISHED', kg FROM ref",
        "INSERT INTO files (original_name, mime_type, destination, file_name, path, size, \
             uploaded_by) \
         SELECT n, 'application/pdf', '', n, n, 8, usr \
         FROM ref, unnest(ARRAY['coa.pdf', 'hoa-don.pdf', 'mat.pdf']) n",
        "INSERT INTO vendor_lots (id, item_id, vendor_lot_code, coa_file_id) \
         SELECT vl, raw, 'L-01', (SELECT id FROM files WHERE path = 'coa.pdf') FROM ref",
        "INSERT INTO lots (id, lot_code, item_id, vendor_lot_id, unit_cost_vnd, received_at) \
         SELECT lot, 'LOT1', raw, vl, 0, now() FROM ref",
        "INSERT INTO goods_receipts (id, gr_number, source_type, seller_name, invoice_no, \
             invoice_date, invoice_file_id, received_by, status, posted_at, posted_by) \
         SELECT gr, 'GR2612-0001', 'DIRECT', 'Đại Dương Xanh', '0012', '2026-12-01', \
                (SELECT id FROM files WHERE path = 'hoa-don.pdf'), usr, 'POSTED', now(), usr \
         FROM ref",
        "INSERT INTO goods_receipt_lines (gr_id, line_no, item_id, uom_id, uom_code, uom_name, \
             conversion_factor, received_qty, invoice_qty, storage_bin_id, lot_id, exchange_rate) \
         SELECT gr, 1, raw, kg, 'KG', 'Kg', 1, 10, 10, bin, lot, 1 FROM ref",
        "INSERT INTO boms (id, item_id, production_type, version, output_qty, uom_id, uom_code, \
             uom_name, conversion_factor, effective_from, created_by) \
         SELECT bom, semi, 'COMPOUNDING', 1, 1, kg, 'KG', 'Kg', 1, '2026-12-01', usr FROM ref",
        "INSERT INTO production_orders (order_number, production_type, item_id, bom_id, \
             batch_no, planned_qty, uom_id, uom_code, uom_name, conversion_factor, \
             planned_start, planned_end, created_by) \
         SELECT 'MO1', 'COMPOUNDING', semi, bom, 'ME-01', 1, kg, 'KG', 'Kg', 1, '2026-12-01', \
                '2026-12-02', usr FROM ref",
        "INSERT INTO stock_issues (id, issue_number, issue_type, production_order_id, status, \
             posted_at, posted_by, created_by) \
         SELECT issue, 'GI1', 'PRODUCTION', (SELECT id FROM production_orders), 'POSTED', \
                now(), usr, usr FROM ref",
        "INSERT INTO stock_issue_lines (id, issue_id, line_no, item_id, lot_id, storage_bin_id, \
             uom_id, uom_code, uom_name, conversion_factor, qty, planned_qty) \
         SELECT line, issue, 1, raw, lot, bin, kg, 'KG', 'Kg', 1, 2.5, 2.5 FROM ref",
        "INSERT INTO inventory_movements (movement_type, item_id, lot_id, storage_bin_id, \
             qty_base, unit_cost_vnd, value_vnd, issue_line_id, created_by) \
         SELECT 'ISSUE', raw, lot, bin, -2.5, 0, 0, line, usr FROM ref",
    ] {
        sqlx::query(statement).execute(&mut *tx).await.unwrap();
    }
    sqlx::query("UPDATE production_orders SET id = $1")
        .bind(order)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE stock_issues SET production_order_id = $1")
        .bind(order)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let path = format!("/api/v1/production-orders/{order}/dossier");
    let zip_path = format!("{path}/download");
    let maker = http.signed_in(&[codes::PRODUCTION_ORDER_VIEW]).await;
    let viewer = http
        .signed_in(&[codes::PRODUCTION_ORDER_VIEW, codes::STOCK_VIEW])
        .await;
    let buyer = http
        .signed_in(&[
            codes::PRODUCTION_ORDER_VIEW,
            codes::STOCK_VIEW,
            codes::GOODS_RECEIPT_VIEW,
            codes::VENDOR_INVOICE_VIEW,
        ])
        .await;
    let half = http
        .signed_in(&[
            codes::PRODUCTION_ORDER_VIEW,
            codes::STOCK_VIEW,
            codes::GOODS_RECEIPT_VIEW,
        ])
        .await;
    assert_eq!(http.get(&path, "").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(http.get(&path, &maker).await.status, StatusCode::FORBIDDEN);
    for cookie in [&viewer, &half] {
        let refused = http.get(&zip_path, cookie).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
    }

    let shown = http.get(&path, &viewer).await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    assert_eq!(shown.body["order"]["batch_no"], "ME-01");
    assert_eq!(shown.body["file_count"], 2);
    assert_eq!(shown.body["total_bytes"], 16);
    assert_eq!(shown.body["missing_count"], 0);
    let material = &shown.body["batches"][0]["materials"][0];
    assert_eq!(material["qty_base"], "2.5");
    assert_eq!(material["base_uom_code"], "KG");
    assert_eq!(material["receipt"]["gr_number"], "GR2612-0001");
    assert_eq!(material["vendor_lot"]["vendor_lot_code"], "L-01");
    assert_eq!(material["produced_by_order_id"], Value::Null);
    assert_eq!(
        material["coa"],
        json!({ "original_name": "coa.pdf", "size_bytes": 8 })
    );
    assert_eq!(material["invoices"][0]["source"], "GOODS_RECEIPT");
    assert_eq!(material["invoices"][0]["number"], "0012");
    assert_eq!(material["missing"], json!([]));

    let file = http.get(&zip_path, &buyer).await;
    assert_eq!(file.status, StatusCode::OK, "{}", file.body);
    assert_eq!(file.header(header::CONTENT_TYPE), "application/zip");
    assert_eq!(file.header(header::CACHE_CONTROL), "no-store");
    assert_eq!(
        file.header(header::CONTENT_LENGTH),
        file.bytes.len().to_string()
    );
    let disposition = file.header(header::CONTENT_DISPOSITION);
    assert!(
        disposition.starts_with("attachment") && disposition.contains("ho-so-me_ME-01.zip"),
        "{disposition}"
    );
    let mut archive = zip::ZipArchive::new(Cursor::new(file.bytes)).unwrap();
    for (name, content) in [
        ("01_ME-01_BTP/COA/NIA_L-01.pdf", "%PDF coa"),
        (
            "01_ME-01_BTP/Hoa-don/Dai-Duong-Xanh_0012.pdf",
            "%PDF hoá đơn",
        ),
    ] {
        let mut text = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, content, "{name}");
    }
    assert_eq!(archive.len(), 2);

    let missing = format!("/api/v1/production-orders/{}/dossier", Uuid::now_v7());
    assert_eq!(
        http.get(&missing, &viewer).await.status,
        StatusCode::NOT_FOUND
    );

    sqlx::query(
        "UPDATE vendor_lots SET coa_file_id = (SELECT id FROM files WHERE path = 'mat.pdf')",
    )
    .execute(&http.pool)
    .await
    .unwrap();
    let lost = http.get(&zip_path, &buyer).await;
    assert_eq!(lost.status, StatusCode::CONFLICT, "{}", lost.body);
    assert!(lost.body["error"].as_str().unwrap().contains("mat.pdf"));

    sqlx::query("UPDATE vendor_lots SET coa_file_id = NULL")
        .execute(&http.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE goods_receipts SET invoice_file_id = NULL")
        .execute(&http.pool)
        .await
        .unwrap();
    let empty = http.get(&zip_path, &buyer).await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrator = "infrastructure::postgres::MIGRATOR")]
async fn collecting_from_a_customer_over_http(pool: PgPool) {
    let http = Http::new(pool).await;
    let cashier = http
        .signed_in(&[
            codes::CUSTOMER_RECEIPT_VIEW,
            codes::CUSTOMER_RECEIPT_CREATE,
            codes::CUSTOMER_RECEIPT_UPDATE,
            codes::CUSTOMER_RECEIPT_APPROVE,
        ])
        .await;
    let chief = http
        .signed_in(&[
            codes::CUSTOMER_RECEIPT_VIEW,
            codes::CUSTOMER_RECEIPT_APPROVE,
        ])
        .await;
    let customer: Uuid = sqlx::query_scalar(
        "INSERT INTO customers (code, name, tax_code) VALUES ('K1', 'Khách 1', '0301') \
         RETURNING id",
    )
    .fetch_one(&http.pool)
    .await
    .unwrap();
    let invoice: Uuid = sqlx::query_scalar(
        "INSERT INTO customer_invoices (invoice_number, kind, customer_id, series, number, \
         invoice_date, due_date, subtotal, status, created_by, posted_at, posted_by) \
         SELECT 'SI2601-0001', 'INVOICE', $1, '1C26TAA', '0001', DATE '2026-01-02', \
                DATE '2026-02-01', 1000, 'POSTED', u.id, now(), u.id \
         FROM users u LIMIT 1 RETURNING id",
    )
    .bind(customer)
    .fetch_one(&http.pool)
    .await
    .unwrap();

    let body = json!({
        "customer_id": customer, "receipt_date": "2026-01-10", "method": "BANK_TRANSFER",
        "amount": "800", "allocations": [{ "invoice_id": invoice, "amount": "600" }],
    });
    let refused = http
        .post("/api/v1/customer-receipts", &chief, body.clone())
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let mut over = body.clone();
    over["amount"] = json!("5000");
    over["allocations"][0]["amount"] = json!("1001");
    let over = http.post("/api/v1/customer-receipts", &cashier, over).await;
    assert_eq!(over.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(over.body["error"].as_str().unwrap().contains("SI2601-0001"));

    let draft = http.post("/api/v1/customer-receipts", &cashier, body).await;
    assert_eq!(draft.status, StatusCode::CREATED, "{}", draft.body);
    assert!(
        draft.body["receipt_number"]
            .as_str()
            .unwrap()
            .starts_with("RC")
    );
    assert_eq!(draft.body["customer"]["code"], "K1");
    assert_eq!(draft.body["unallocated_amount"], "200");
    assert_eq!(draft.body["allocations"][0]["invoice"]["kind"], "INVOICE");
    assert_eq!(draft.body["allocations"][0]["invoice"]["series"], "1C26TAA");
    let path = format!(
        "/api/v1/customer-receipts/{}",
        draft.body["id"].as_str().unwrap()
    );
    let edit = json!({ "revision": draft.body["revision"], "reference_no": "UNC-01" });
    let saved = http
        .send(Method::PATCH, &path, &cashier, Some(edit.clone()))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let stale = http.send(Method::PATCH, &path, &cashier, Some(edit)).await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.body["code"], "STALE");

    let sent = http
        .post(
            &format!("{path}/submit"),
            &cashier,
            json!({ "revision": saved.body["revision"] }),
        )
        .await;
    assert_eq!(sent.body["status"], "PENDING_APPROVAL", "{}", sent.body);
    let seen = json!({ "revision": sent.body["revision"] });
    let own = http
        .post(&format!("{path}/approve"), &cashier, seen.clone())
        .await;
    assert_eq!(own.status, StatusCode::FORBIDDEN);
    let posted = http.post(&format!("{path}/approve"), &chief, seen).await;
    assert_eq!(posted.status, StatusCode::OK, "{}", posted.body);
    assert_eq!(posted.body["status"], "POSTED");
    assert_eq!(posted.body["allocations"][0]["invoice_outstanding"], "400");

    let listed = http
        .get("/api/v1/customer-receipts?has_unallocated=true", &chief)
        .await;
    assert_eq!(listed.body["pagination"]["total"], 1, "{}", listed.body);
    let summary = http
        .get("/api/v1/receivables/summary?as_of=2026-02-11", &chief)
        .await;
    assert_eq!(summary.status, StatusCode::OK, "{}", summary.body);
    assert_eq!(summary.body["items"][0]["customer"]["code"], "K1");
    assert_eq!(summary.body["items"][0]["overdue_1_30"], "400");
    assert_eq!(summary.body["totals"][0]["advance"], "200");
    assert_eq!(summary.body["totals"][0]["net"], "200");
    let open = http
        .get(
            &format!("/api/v1/receivables/invoices?overdue=true&customer_id={customer}"),
            &chief,
        )
        .await;
    assert_eq!(open.body["items"][0]["outstanding_amount"], "400");
    assert_eq!(open.body["items"][0]["kind"], "INVOICE");

    let file = exported(
        &http,
        "/api/v1/receivables/summary/export?as_of=2026-02-11",
        &chief,
    )
    .await;
    assert_eq!(
        sheet_column(&file, "Công nợ theo khách", "Quá 1–30 ngày"),
        ["400"]
    );
    assert_eq!(sheet_column(&file, "Tổng hợp", "Còn phải thu"), ["200"]);
    let file = exported(
        &http,
        "/api/v1/receivables/invoices/export?overdue=true",
        &chief,
    )
    .await;
    assert_eq!(
        sheet_column(&file, "Hoá đơn còn nợ", "Số nội bộ"),
        ["SI2601-0001"]
    );
    assert_eq!(sheet_column(&file, "Hoá đơn còn nợ", "Còn nợ"), ["400"]);

    let statement = format!("/api/v1/customers/{customer}/statement");
    let found = http
        .get(
            &format!("{statement}?from=2026-01-01&to=2026-01-31&currency=VND"),
            &chief,
        )
        .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    assert_eq!(found.body["customer"]["tax_code"], "0301");
    assert_eq!(found.body["company"]["name"], "");
    assert_eq!(found.body["currencies"], json!(["VND"]));
    assert_eq!(found.body["opening_balance"], "0");
    assert_eq!(found.body["entries"][0]["doc_kind"], "INVOICE");
    assert_eq!(found.body["entries"][0]["reference"], "1C26TAA 0001");
    assert_eq!(found.body["entries"][1]["doc_kind"], "RECEIPT");
    assert_eq!(found.body["entries"][1]["reference"], "UNC-01");
    assert_eq!(found.body["entries"][1]["balance"], "200");
    assert_eq!(found.body["closing_balance"], "200");
    let backwards = http
        .get(
            &format!("{statement}?from=2026-02-01&to=2026-01-31"),
            &chief,
        )
        .await;
    assert_eq!(backwards.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        backwards.body["error"]
            .as_str()
            .unwrap()
            .contains("Từ ngày")
    );
    let unknown = http
        .get(
            &format!("/api/v1/customers/{}/statement", Uuid::now_v7()),
            &chief,
        )
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let file = exported(
        &http,
        &format!("{statement}/export?from=2026-01-01&to=2026-01-31"),
        &chief,
    )
    .await;
    assert_eq!(
        sheet_column(&file, "Đối chiếu công nợ", "Số dư"),
        ["0", "1000", "200", "", "200"]
    );

    let silent = http
        .post(&format!("{path}/cancel"), &chief, json!({ "reason": " " }))
        .await;
    assert_eq!(silent.status, StatusCode::UNPROCESSABLE_ENTITY);
    let cancelled = http
        .post(
            &format!("{path}/cancel"),
            &chief,
            json!({ "reason": "Thu nhầm" }),
        )
        .await;
    assert_eq!(cancelled.body["status"], "CANCELLED", "{}", cancelled.body);
}
