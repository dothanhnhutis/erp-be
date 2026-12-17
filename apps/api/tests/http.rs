use std::net::{Ipv6Addr, SocketAddr};

use application::security::password::hash_password;
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::connect_info::MockConnectInfo,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use domain::permissions::codes;
use erp_api::{router::create_routes, state::AppState};
use infrastructure::seed::system::sync_system;
use serde_json::{Value, json};
use shared::config::AppConfig;
use sqlx::PgPool;
use tokio::sync::watch;
use tower::ServiceExt;
use uuid::Uuid;

const PASSWORD: &str = "Mat-khau-thu@1";

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

impl Reply {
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

fn config() -> AppConfig {
    let redis = std::env::var("REDIS_URL").expect("cần REDIS_URL để chạy test HTTP");
    AppConfig::from_lookup(&move |key| {
        let value = match key {
            "ACCESS_TOKEN_NAME" => "access_token",
            "REFRESH_TOKEN_NAME" => "refresh_token",
            "REFRESH_TOKEN_TTL_SECS" | "MAX_REFRESH_TOKEN_TTL_SECS" => "86400",
            "JWT_SECRET" => "khoa-chi-dung-trong-test-http-0123456789",
            "SESSION_CACHE_TTL_SECS" | "SESSION_DB_SYNC_SECS" => "60",
            "STORAGE_ENDPOINT" | "STORAGE_PUBLIC_BASE_URL" => "http://localhost:9",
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
        sync_system(&pool).await.unwrap();
        let (stop, rx) = watch::channel(false);
        let state = AppState::with_pool(&config(), pool.clone(), rx).await;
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
                "phases": [{ "code": "A", "name": "Pha A" }],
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
