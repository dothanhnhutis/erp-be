use chrono::{Duration, NaiveTime};
use ipnet::IpNet;
use jsonwebtoken::{DecodingKey, EncodingKey};
use std::{env, fmt, net::IpAddr, num::ParseIntError, str::FromStr};
use thiserror::Error;

/// Môi trường chạy, đọc từ `APP_ENV` (`dev` | `test` | `production`, mặc định `dev`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Dev,
    Test,
    Production,
}

impl AppEnv {
    pub fn from_env() -> Result<Self, ConfigError> {
        let raw = optional("APP_ENV", "dev")?;
        raw.parse().map_err(|_| ConfigError::InvalidValue {
            key: "APP_ENV",
            value: raw,
        })
    }

    pub fn is_production(self) -> bool {
        self == AppEnv::Production
    }
}

impl FromStr for AppEnv {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dev" | "development" | "local" => Ok(AppEnv::Dev),
            "test" => Ok(AppEnv::Test),
            "prod" | "production" => Ok(AppEnv::Production),
            _ => Err(()),
        }
    }
}

impl fmt::Display for AppEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AppEnv::Dev => "dev",
            AppEnv::Test => "test",
            AppEnv::Production => "production",
        })
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    // server
    pub app_env: AppEnv,
    pub host: String,
    pub port: u16,
    // log
    pub log_filter: String,
    // databse
    pub db_url: String,
    // cache
    pub redis_url: String,
    // session
    pub access_token_name: String,
    pub access_token_ttl_secs: i64,
    pub refresh_token_name: String,
    pub refresh_token_ttl_secs: i64,
    pub max_refresh_token_ttl_secs: i64,
    pub jwt_enc: EncodingKey,
    pub jwt_dec: DecodingKey,
    /// TTL của bản cache phiên trong Redis (giây). Ngắn hơn session TTL để giới hạn staleness.
    pub session_cache_ttl_secs: i64,
    /// Khoảng tối thiểu giữa 2 lần ghi `expires_at` xuống DB (giây) — throttle.
    pub session_db_sync_secs: i64,
    // cookie
    pub cookie_secure: bool,
    pub cookie_domain: Option<String>,
    // rate limit
    /// Request/phút cho mỗi user có access token hợp lệ (`RATE_LIMIT_USER_PER_MIN`, 0 = tắt).
    pub rate_limit_user_per_min: u32,
    /// Request/phút cho mỗi IP chưa đăng nhập (`RATE_LIMIT_ANON_PER_MIN`, 0 = tắt).
    pub rate_limit_anon_per_min: u32,
    /// Proxy tin cậy (`TRUSTED_PROXIES`): chỉ đọc `X-Forwarded-For` khi request đến từ đây.
    pub trusted_proxies: Vec<IpNet>,
    // cors
    /// Origin được gọi API từ trình duyệt, kèm cookie (`CORS_ALLOWED_ORIGINS`). Rỗng = tắt CORS.
    pub cors_allowed_origins: Vec<String>,
    // file
    pub storage: StorageConfig,
    /// Xoá file avatar cũ khỏi storage sau bao lâu (`AVATAR_DELETE_DELAY_SECS`, mặc định 1 giờ):
    /// client đang giữ URL cũ (danh sách đang mở) vẫn hiện được ảnh trong lúc đó.
    pub avatar_delete_delay_secs: u32,
    /// Phiếu nhập được nhận vượt số đặt của dòng PO tối đa bao nhiêu % (0–100, mặc định 0).
    pub gr_over_receipt_pct: u32,
    /// Hoá đơn NCC: đơn giá lệch so với phiếu nhập quá bao nhiêu % thì cần duyệt (0–100, mặc
    /// định 0 = lệch bao nhiêu cũng cần duyệt).
    pub vendor_invoice_price_tolerance_pct: u32,
    /// Hoá đơn NCC: tổng lập hoá đơn của dòng PO vượt lượng đặt quá bao nhiêu % thì cần duyệt
    /// (0–100, mặc định 0).
    pub vendor_invoice_qty_tolerance_pct: u32,
    /// Ngưỡng mặc định của các API cảnh báo kho.
    pub stock_alerts: StockAlertConfig,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("missing required env var `{0}`")]
    Missing(&'static str),

    #[error("env var `{0}` is not valid UTF-8")]
    NotUnicode(&'static str),

    #[error("invalid value for `{key}`: {value:?}")]
    InvalidValue { key: &'static str, value: String },

    #[error("`{key}={value}` chưa được hỗ trợ")]
    Unsupported { key: &'static str, value: String },

    #[error("invalid value for `{key}`: {value:?}")]
    InvalidNumber {
        key: &'static str,
        value: String,
        #[source]
        source: ParseIntError,
    },
}

pub fn required(key: &'static str) -> Result<String, ConfigError> {
    env::var(key).map_err(|e| match e {
        env::VarError::NotPresent => ConfigError::Missing(key),
        env::VarError::NotUnicode(_) => ConfigError::NotUnicode(key),
    })
}

/// Tên biến môi trường chứa chuỗi kết nối Postgres (trùng với tên `sqlx-cli` đọc).
pub const DATABASE_URL: &str = "DATABASE_URL";

/// Đọc chuỗi kết nối database. Dùng chung cho api và erp-seeder.
pub fn database_url() -> Result<String, ConfigError> {
    required(DATABASE_URL)
}

pub fn optional(key: &'static str, default: &str) -> Result<String, ConfigError> {
    match env::var(key) {
        Ok(v) => Ok(v),
        Err(env::VarError::NotPresent) => Ok(default.to_owned()),
        Err(env::VarError::NotUnicode(_)) => Err(ConfigError::NotUnicode(key)),
    }
}

fn optional_u32(key: &'static str, default: u32) -> Result<u32, ConfigError> {
    let raw = optional(key, &default.to_string())?;
    raw.trim()
        .parse::<u32>()
        .map_err(|source| ConfigError::InvalidNumber {
            key,
            value: raw.clone(),
            source,
        })
}

/// Phần trăm 0–100.
fn percent(value: u32, key: &'static str) -> Result<u32, ConfigError> {
    if value > 100 {
        return Err(ConfigError::InvalidValue {
            key,
            value: value.to_string(),
        });
    }
    Ok(value)
}

/// `CORS_ALLOWED_ORIGINS`: danh sách origin `scheme://host[:port]`, ngăn cách bằng dấu phẩy
/// (vd `http://localhost:3000, https://erp.example.com, tauri://localhost`).
/// Bỏ `/` ở cuối; từ chối `*` (CORS gửi kèm cookie không cho phép wildcard), path, query.
pub fn parse_cors_origins(raw: &str) -> Result<Vec<String>, ConfigError> {
    let invalid = |value: &str| ConfigError::InvalidValue {
        key: "CORS_ALLOWED_ORIGINS",
        value: value.to_owned(),
    };
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let origin = s.trim_end_matches('/');
            let (scheme, host) = origin.split_once("://").ok_or_else(|| invalid(s))?;
            let scheme_ok = scheme
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
            let host_ok = !host.is_empty()
                && host.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']')
                });
            if scheme_ok && host_ok {
                Ok(origin.to_ascii_lowercase())
            } else {
                Err(invalid(s))
            }
        })
        .collect()
}

/// `TRUSTED_PROXIES`: danh sách IP hoặc CIDR, ngăn cách bằng dấu phẩy
/// (vd `127.0.0.1, 10.0.0.0/8, ::1`). Chuỗi rỗng → không tin proxy nào.
pub fn parse_trusted_proxies(raw: &str) -> Result<Vec<IpNet>, ConfigError> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<IpNet>()
                .or_else(|_| s.parse::<IpAddr>().map(IpNet::from))
                .map_err(|_| ConfigError::InvalidValue {
                    key: "TRUSTED_PROXIES",
                    value: s.to_owned(),
                })
        })
        .collect()
}

impl AppConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let port_raw = optional("SERVER_PORT", "4000")?;
        let port = port_raw
            .parse::<u16>()
            .map_err(|source| ConfigError::InvalidNumber {
                key: "SERVER_PORT",
                value: port_raw.clone(),
                source,
            })?;

        let cookie_secure_raw = optional("COOKIE_SECURE", "0")?;
        let cookie_secure = cookie_secure_raw == "1" || cookie_secure_raw == "true";

        let access_token_ttl_secs_raw = optional("ACCESS_TOKEN_TTL_SECS", "900")?;
        let access_token_ttl_secs = access_token_ttl_secs_raw.parse::<i64>().map_err(|source| {
            ConfigError::InvalidNumber {
                key: "ACCESS_TOKEN_TTL_SECS",
                value: access_token_ttl_secs_raw.clone(),
                source,
            }
        })?;

        let refresh_token_ttl_secs_raw = optional("REFRESH_TOKEN_TTL_SECS", "900")?;
        let refresh_token_ttl_secs =
            refresh_token_ttl_secs_raw
                .parse::<i64>()
                .map_err(|source| ConfigError::InvalidNumber {
                    key: "REFRESH_TOKEN_TTL_SECS",
                    value: refresh_token_ttl_secs_raw.clone(),
                    source,
                })?;

        let max_refresh_token_ttl_secs_raw = optional("MAX_REFRESH_TOKEN_TTL_SECS", "900")?;
        let max_refresh_token_ttl_secs =
            max_refresh_token_ttl_secs_raw
                .parse::<i64>()
                .map_err(|source| ConfigError::InvalidNumber {
                    key: "MAX_REFRESH_TOKEN_TTL_SECS",
                    value: max_refresh_token_ttl_secs_raw.clone(),
                    source,
                })?;

        let session_cache_ttl_secs_raw = required("SESSION_CACHE_TTL_SECS")?;
        let session_cache_ttl_secs =
            session_cache_ttl_secs_raw
                .parse::<i64>()
                .map_err(|source| ConfigError::InvalidNumber {
                    key: "SESSION_CACHE_TTL_SECS",
                    value: session_cache_ttl_secs_raw.clone(),
                    source,
                })?;
        let session_db_sync_secs_raw = required("SESSION_DB_SYNC_SECS")?;
        let session_db_sync_secs = session_db_sync_secs_raw.parse::<i64>().map_err(|source| {
            ConfigError::InvalidNumber {
                key: "SESSION_DB_SYNC_SECS",
                value: session_db_sync_secs_raw.clone(),
                source,
            }
        })?;

        let jwt_secret: String = required("JWT_SECRET")?;

        Ok(Self {
            app_env: AppEnv::from_env()?,
            host: optional("SERVER_HOST", "0.0.0.0")?,
            port,
            log_filter: optional(
                "LOG_FILTER",
                "info,erp_api=debug,tower_http=debug,sqlx=warn",
            )?,
            // token
            access_token_name: required("ACCESS_TOKEN_NAME")?,
            access_token_ttl_secs,
            refresh_token_name: required("REFRESH_TOKEN_NAME")?,
            refresh_token_ttl_secs,
            max_refresh_token_ttl_secs,
            //jwt
            jwt_enc: EncodingKey::from_secret(jwt_secret.as_bytes()),
            jwt_dec: DecodingKey::from_secret(jwt_secret.as_bytes()),
            // session
            session_cache_ttl_secs,
            session_db_sync_secs,
            // cookie
            cookie_domain: optional("COOKIE_DOMAIN", "").ok(),
            cookie_secure,
            // rate limit
            rate_limit_user_per_min: optional_u32("RATE_LIMIT_USER_PER_MIN", 600)?,
            rate_limit_anon_per_min: optional_u32("RATE_LIMIT_ANON_PER_MIN", 120)?,
            trusted_proxies: parse_trusted_proxies(&optional("TRUSTED_PROXIES", "")?)?,
            // cors
            cors_allowed_origins: parse_cors_origins(&optional("CORS_ALLOWED_ORIGINS", "")?)?,
            storage: StorageConfig::from_env()?,
            avatar_delete_delay_secs: optional_u32("AVATAR_DELETE_DELAY_SECS", 3600)?,
            gr_over_receipt_pct: percent(
                optional_u32("GR_OVER_RECEIPT_PCT", 0)?,
                "GR_OVER_RECEIPT_PCT",
            )?,
            vendor_invoice_price_tolerance_pct: percent(
                optional_u32("VENDOR_INVOICE_PRICE_TOLERANCE_PCT", 0)?,
                "VENDOR_INVOICE_PRICE_TOLERANCE_PCT",
            )?,
            vendor_invoice_qty_tolerance_pct: percent(
                optional_u32("VENDOR_INVOICE_QTY_TOLERANCE_PCT", 0)?,
                "VENDOR_INVOICE_QTY_TOLERANCE_PCT",
            )?,
            stock_alerts: StockAlertConfig::from_lookup(&env_lookup)?,
            db_url: database_url()?,
            redis_url: required("REDIS_URL")?,
        })
    }
}

pub struct TokenConfig {
    pub jwt_enc: EncodingKey,
    pub jwt_dec: DecodingKey,
    pub access_ttl: Duration,
    pub refresh_ttl: Duration,
    pub max_refresh_ttl: Duration,
}

impl From<&AppConfig> for TokenConfig {
    fn from(value: &AppConfig) -> Self {
        Self {
            jwt_enc: value.jwt_enc.clone(),
            jwt_dec: value.jwt_dec.clone(),
            access_ttl: Duration::seconds(value.access_token_ttl_secs),
            refresh_ttl: Duration::seconds(value.refresh_token_ttl_secs),
            max_refresh_ttl: Duration::seconds(value.max_refresh_token_ttl_secs),
        }
    }
}

pub struct SessionConfig {
    pub cache_ttl: Duration,
    pub db_sync: Duration,
}

impl From<&AppConfig> for SessionConfig {
    fn from(value: &AppConfig) -> Self {
        Self {
            cache_ttl: Duration::seconds(value.session_cache_ttl_secs),
            db_sync: Duration::seconds(value.session_db_sync_secs),
        }
    }
}

// ==========================================================
// Worker + mail
// ==========================================================

/// Đọc biến môi trường qua một hàm tra cứu → test được mà không phải sửa env của tiến trình.
struct Lookup<'a>(&'a dyn Fn(&str) -> Option<String>);

impl Lookup<'_> {
    fn opt(&self, key: &'static str) -> Option<String> {
        (self.0)(key)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }

    fn req(&self, key: &'static str) -> Result<String, ConfigError> {
        self.opt(key).ok_or(ConfigError::Missing(key))
    }

    fn parse_or<T: FromStr>(&self, key: &'static str, default: T) -> Result<T, ConfigError> {
        match self.opt(key) {
            None => Ok(default),
            Some(value) => value
                .parse()
                .map_err(|_| ConfigError::InvalidValue { key, value }),
        }
    }
}

fn env_lookup(key: &str) -> Option<String> {
    env::var(key).ok()
}

/// Cấu hình erp-worker. Tách khỏi `AppConfig` để worker không cần JWT/cookie/session.
/// Không derive Debug: chứa URL có mật khẩu.
#[derive(Clone)]
pub struct WorkerConfig {
    pub app_env: AppEnv,
    pub log_filter: String,
    pub database_url: String,
    pub rabbitmq_url: String,
    /// `REDIS_URL` (dùng chung với API): publish thông báo trong app lên kênh pub/sub.
    pub redis_url: String,
    /// Gốc URL frontend, dùng dựng link trong email (vd `https://erp.example.com`).
    pub web_app_url: String,
    pub activation_token_ttl: Duration,
    /// Hạn link đặt lại mật khẩu (`PASSWORD_RESET_TOKEN_TTL_SECS`, mặc định 30 phút).
    pub password_reset_token_ttl: Duration,
    pub mail: MailConfig,
    pub storage: StorageConfig,
    /// Ngưỡng của thông báo cảnh báo kho hằng ngày.
    pub stock_alerts: StockAlertConfig,
    pub schedule: ScheduleConfig,
}

impl WorkerConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let env = Lookup(&env_lookup);
        Ok(Self {
            app_env: AppEnv::from_env()?,
            log_filter: env
                .opt("WORKER_LOG")
                .unwrap_or_else(|| "info,erp_worker=debug,sqlx=warn,lapin=warn".to_owned()),
            database_url: database_url()?,
            rabbitmq_url: env.req("RABBITMQ_URL")?,
            redis_url: env.req("REDIS_URL")?,
            web_app_url: env.req("WEB_APP_URL")?,
            activation_token_ttl: Duration::seconds(
                env.parse_or("ACTIVATION_TOKEN_TTL_SECS", 72 * 3600_i64)?,
            ),
            password_reset_token_ttl: Duration::seconds(
                env.parse_or("PASSWORD_RESET_TOKEN_TTL_SECS", 30 * 60_i64)?,
            ),
            mail: MailConfig::from_lookup(&env_lookup)?,
            storage: StorageConfig::from_lookup(&env_lookup)?,
            stock_alerts: StockAlertConfig::from_lookup(&env_lookup)?,
            schedule: ScheduleConfig::from_lookup(&env_lookup)?,
        })
    }
}

/// Số ngày 1–3650 (`parse_or` + kiểm khoảng).
fn days_or(env: &Lookup<'_>, key: &'static str, default: u32) -> Result<u32, ConfigError> {
    let days: u32 = env.parse_or(key, default)?;
    if !(1..=3650).contains(&days) {
        return Err(ConfigError::InvalidValue {
            key,
            value: days.to_string(),
        });
    }
    Ok(days)
}

/// Ngưỡng cảnh báo kho mặc định, dùng chung API và worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StockAlertConfig {
    /// `STOCK_EXPIRY_WARNING_DAYS` (1–3650, mặc định 90): báo trước hạn dùng, khi hàng không đặt
    /// ngưỡng riêng.
    pub expiry_warning_days: u32,
    /// `STOCK_RETEST_WARNING_DAYS` (1–3650, mặc định 30): báo trước ngày kiểm lại.
    pub retest_warning_days: u32,
}

impl StockAlertConfig {
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let env = Lookup(get);
        Ok(Self {
            expiry_warning_days: days_or(&env, "STOCK_EXPIRY_WARNING_DAYS", 90)?,
            retest_warning_days: days_or(&env, "STOCK_RETEST_WARNING_DAYS", 30)?,
        })
    }
}

/// Lịch chạy hằng ngày của worker (giờ Việt Nam).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleConfig {
    /// `STOCK_ALERT_DIGEST_AT` (`HH:MM`, mặc định `07:00`): giờ tạo thông báo cảnh báo kho và
    /// dọn thông báo cũ.
    pub stock_alert_digest_at: NaiveTime,
    /// `NOTIFICATION_RETENTION_DAYS` (1–3650, mặc định 180): xoá thông báo cũ hơn số ngày này.
    pub notification_retention_days: u32,
}

impl ScheduleConfig {
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let env = Lookup(get);
        let stock_alert_digest_at = match env.opt("STOCK_ALERT_DIGEST_AT") {
            None => NaiveTime::from_hms_opt(7, 0, 0).expect("07:00 hợp lệ"),
            Some(value) => NaiveTime::parse_from_str(&value, "%H:%M").map_err(|_| {
                ConfigError::InvalidValue {
                    key: "STOCK_ALERT_DIGEST_AT",
                    value,
                }
            })?,
        };
        Ok(Self {
            stock_alert_digest_at,
            notification_retention_days: days_or(&env, "NOTIFICATION_RETENTION_DAYS", 180)?,
        })
    }
}

/// Lưu trữ file kiểu S3: Cloudflare R2 (production) hoặc emulator S3 như Floci (dev).
///
/// - Bucket public (avatar, ảnh hàng hoá): đọc thẳng qua `public_base_url` (custom domain gắn
///   vào bucket R2).
/// - Bucket private (tài liệu hàng hoá): không gắn domain, chỉ đọc qua URL ký tạm thời. R2 đặt
///   quyền public ở mức bucket, không theo từng file, nên phải là bucket riêng.
#[derive(Clone, PartialEq, Eq)]
pub struct StorageConfig {
    /// `STORAGE_ENDPOINT`, vd `https://<ACCOUNT_ID>.r2.cloudflarestorage.com`, `http://localhost:4566`.
    pub endpoint: String,
    /// `STORAGE_REGION` (mặc định `auto` — giá trị R2 yêu cầu).
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    /// `STORAGE_PUBLIC_BUCKET`
    pub public_bucket: String,
    /// `STORAGE_PUBLIC_BASE_URL`: gốc URL công khai của bucket public, không có `/` cuối
    /// (vd `https://cdn.example.com`, dev: `http://localhost:4566/erp-public`).
    pub public_base_url: String,
    /// `STORAGE_PRIVATE_BUCKET` (mặc định `erp-private`).
    pub private_bucket: String,
}

impl fmt::Debug for StorageConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageConfig")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"***")
            .field("public_bucket", &self.public_bucket)
            .field("public_base_url", &self.public_base_url)
            .field("private_bucket", &self.private_bucket)
            .finish()
    }
}

impl StorageConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&env_lookup)
    }

    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let env = Lookup(get);
        let http_url = |key: &'static str| -> Result<String, ConfigError> {
            let value = env.req(key)?;
            if value.starts_with("http://") || value.starts_with("https://") {
                Ok(value.trim_end_matches('/').to_owned())
            } else {
                Err(ConfigError::InvalidValue { key, value })
            }
        };
        Ok(Self {
            endpoint: http_url("STORAGE_ENDPOINT")?,
            region: env.opt("STORAGE_REGION").unwrap_or_else(|| "auto".to_owned()),
            access_key_id: env.req("STORAGE_ACCESS_KEY_ID")?,
            secret_access_key: env.req("STORAGE_SECRET_ACCESS_KEY")?,
            public_bucket: env.req("STORAGE_PUBLIC_BUCKET")?,
            public_base_url: http_url("STORAGE_PUBLIC_BASE_URL")?,
            private_bucket: env
                .opt("STORAGE_PRIVATE_BUCKET")
                .unwrap_or_else(|| "erp-private".to_owned()),
        })
    }
}

/// Cấu hình gửi mail. Thêm nhà cung cấp mới = thêm variant ở đây + adapter ở
/// `infrastructure::mail`, không phải sửa worker/application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailConfig {
    /// Người gửi, vd `ERP <no-reply@erp.vn>`.
    pub from: String,
    pub transport: MailTransport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailTransport {
    Smtp(SmtpConfig),
    // Sau này: GmailApi(..), SendGrid(..)...
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    pub auth: SmtpAuth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTls {
    /// Không mã hoá — chỉ dùng cho SMTP nội bộ/dev (Mailpit).
    None,
    /// Kết nối thường rồi nâng lên TLS (cổng 587).
    StartTls,
    /// TLS ngay từ đầu (cổng 465).
    Tls,
}

#[derive(Clone, PartialEq, Eq)]
pub enum SmtpAuth {
    None,
    /// Gmail App Password, SES, Mailgun, Office365...
    Password {
        username: String,
        password: String,
    },
    // Sau này: XOAuth2 { username, client_id, client_secret, refresh_token }
}

impl fmt::Debug for SmtpAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SmtpAuth::None => f.write_str("None"),
            SmtpAuth::Password { username, .. } => f
                .debug_struct("Password")
                .field("username", username)
                .field("password", &"***")
                .finish(),
        }
    }
}

impl MailConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&env_lookup)
    }

    /// `MAIL_TRANSPORT` (smtp), `MAIL_FROM`, `SMTP_HOST`, `SMTP_PORT`, `SMTP_TLS` (none|starttls|tls),
    /// `SMTP_AUTH` (none|password), `SMTP_USERNAME`, `SMTP_PASSWORD`.
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let env = Lookup(get);
        let from = env.req("MAIL_FROM")?;

        let transport = env
            .opt("MAIL_TRANSPORT")
            .unwrap_or_else(|| "smtp".to_owned())
            .to_ascii_lowercase();
        let transport = match transport.as_str() {
            "smtp" => MailTransport::Smtp(smtp_config(&env)?),
            _ => {
                return Err(ConfigError::Unsupported {
                    key: "MAIL_TRANSPORT",
                    value: transport,
                });
            }
        };

        Ok(Self { from, transport })
    }
}

fn smtp_config(env: &Lookup<'_>) -> Result<SmtpConfig, ConfigError> {
    let tls_raw = env
        .opt("SMTP_TLS")
        .unwrap_or_else(|| "starttls".to_owned())
        .to_ascii_lowercase();
    let tls = match tls_raw.as_str() {
        "none" => SmtpTls::None,
        "starttls" => SmtpTls::StartTls,
        "tls" => SmtpTls::Tls,
        _ => {
            return Err(ConfigError::InvalidValue {
                key: "SMTP_TLS",
                value: tls_raw,
            });
        }
    };
    let default_port = match tls {
        SmtpTls::None => 25,
        SmtpTls::StartTls => 587,
        SmtpTls::Tls => 465,
    };

    let auth_raw = env
        .opt("SMTP_AUTH")
        .unwrap_or_else(|| "none".to_owned())
        .to_ascii_lowercase();
    let auth = match auth_raw.as_str() {
        "none" => SmtpAuth::None,
        "password" => SmtpAuth::Password {
            username: env.req("SMTP_USERNAME")?,
            password: env.req("SMTP_PASSWORD")?,
        },
        "xoauth2" | "oauth2" => {
            return Err(ConfigError::Unsupported {
                key: "SMTP_AUTH",
                value: auth_raw,
            });
        }
        _ => {
            return Err(ConfigError::InvalidValue {
                key: "SMTP_AUTH",
                value: auth_raw,
            });
        }
    };

    Ok(SmtpConfig {
        host: env.req("SMTP_HOST")?,
        port: env.parse_or("SMTP_PORT", default_port)?,
        tls,
        auth,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn storage(pairs: &[(&str, &str)]) -> Result<StorageConfig, ConfigError> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        StorageConfig::from_lookup(&move |k| map.get(k).cloned())
    }

    const STORAGE_OK: [(&str, &str); 5] = [
        ("STORAGE_ENDPOINT", "http://localhost:4566/"),
        ("STORAGE_ACCESS_KEY_ID", "test"),
        ("STORAGE_SECRET_ACCESS_KEY", "bi-mat"),
        ("STORAGE_PUBLIC_BUCKET", "erp-public"),
        ("STORAGE_PUBLIC_BASE_URL", "https://cdn.example.com/"),
    ];

    #[test]
    fn storage_defaults_region_and_trims_urls_and_hides_secret() {
        let cfg = storage(&STORAGE_OK).unwrap();
        assert_eq!(cfg.region, "auto");
        assert_eq!(cfg.endpoint, "http://localhost:4566");
        assert_eq!(cfg.public_base_url, "https://cdn.example.com");
        assert_eq!(cfg.private_bucket, "erp-private");
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("bi-mat") && dbg.contains("***"), "{dbg}");
    }

    #[test]
    fn storage_rejects_missing_or_non_http_values() {
        let mut pairs = STORAGE_OK.to_vec();
        pairs.retain(|(k, _)| *k != "STORAGE_PUBLIC_BUCKET");
        assert!(matches!(storage(&pairs), Err(ConfigError::Missing("STORAGE_PUBLIC_BUCKET"))));

        let mut pairs = STORAGE_OK.to_vec();
        pairs[4] = ("STORAGE_PUBLIC_BASE_URL", "cdn.example.com");
        assert!(matches!(
            storage(&pairs),
            Err(ConfigError::InvalidValue { key: "STORAGE_PUBLIC_BASE_URL", .. })
        ));
    }

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn stock_alert_and_schedule_defaults_and_limits() {
        let alerts = StockAlertConfig::from_lookup(&lookup(&[])).unwrap();
        assert_eq!(
            (alerts.expiry_warning_days, alerts.retest_warning_days),
            (90, 30)
        );
        let alerts =
            StockAlertConfig::from_lookup(&lookup(&[("STOCK_EXPIRY_WARNING_DAYS", "180")]))
                .unwrap();
        assert_eq!(alerts.expiry_warning_days, 180);
        for bad in ["0", "3651", "-1", "abc"] {
            assert!(matches!(
                StockAlertConfig::from_lookup(&lookup(&[("STOCK_RETEST_WARNING_DAYS", bad)])),
                Err(ConfigError::InvalidValue {
                    key: "STOCK_RETEST_WARNING_DAYS",
                    ..
                })
            ));
        }

        let schedule = ScheduleConfig::from_lookup(&lookup(&[])).unwrap();
        assert_eq!(
            schedule.stock_alert_digest_at,
            NaiveTime::from_hms_opt(7, 0, 0).unwrap()
        );
        assert_eq!(schedule.notification_retention_days, 180);
        let schedule =
            ScheduleConfig::from_lookup(&lookup(&[("STOCK_ALERT_DIGEST_AT", "06:30")])).unwrap();
        assert_eq!(
            schedule.stock_alert_digest_at,
            NaiveTime::from_hms_opt(6, 30, 0).unwrap()
        );
        for bad in ["7h", "25:00", "07:00:00"] {
            assert!(matches!(
                ScheduleConfig::from_lookup(&lookup(&[("STOCK_ALERT_DIGEST_AT", bad)])),
                Err(ConfigError::InvalidValue {
                    key: "STOCK_ALERT_DIGEST_AT",
                    ..
                })
            ));
        }
    }

    fn parse(pairs: &[(&str, &str)]) -> Result<MailConfig, ConfigError> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        MailConfig::from_lookup(&move |k| map.get(k).cloned())
    }

    #[test]
    fn cors_origins_are_normalized() {
        let origins =
            parse_cors_origins(" http://localhost:3000/, https://ERP.example.com ,tauri://localhost,")
                .unwrap();
        assert_eq!(
            origins,
            [
                "http://localhost:3000",
                "https://erp.example.com",
                "tauri://localhost"
            ]
        );
        assert!(parse_cors_origins("").unwrap().is_empty());
        assert_eq!(
            parse_cors_origins("http://[::1]:3000").unwrap(),
            ["http://[::1]:3000"]
        );
    }

    #[test]
    fn cors_origins_reject_wildcard_path_and_missing_scheme() {
        for bad in [
            "*",
            "https://*.example.com",
            "https://erp.example.com/app",
            "https://erp.example.com?x=1",
            "localhost:3000",
            "https://",
            "http://local host",
        ] {
            assert!(
                matches!(
                    parse_cors_origins(bad),
                    Err(ConfigError::InvalidValue { key: "CORS_ALLOWED_ORIGINS", .. })
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn trusted_proxies_accept_cidr_and_single_ip() {
        let nets = parse_trusted_proxies(" 127.0.0.1, 10.0.0.0/8 ,::1,").unwrap();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(nets.len(), 3);
        assert!(nets[0].contains(&ip("127.0.0.1")));
        assert!(!nets[0].contains(&ip("127.0.0.2")));
        assert!(nets[1].contains(&ip("10.20.30.40")));
        assert!(nets[2].contains(&ip("::1")));
        assert!(parse_trusted_proxies("").unwrap().is_empty());
    }

    #[test]
    fn trusted_proxies_reject_garbage() {
        let err = parse_trusted_proxies("10.0.0.0/8, nginx").unwrap_err();
        assert!(
            matches!(&err, ConfigError::InvalidValue { key: "TRUSTED_PROXIES", value } if value == "nginx"),
            "{err}"
        );
        assert!(parse_trusted_proxies("10.0.0.0/33").is_err());
    }

    #[test]
    fn mailpit_without_auth() {
        let cfg = parse(&[
            ("MAIL_FROM", "ERP <no-reply@erp.local>"),
            ("SMTP_HOST", "localhost"),
            ("SMTP_PORT", "1025"),
            ("SMTP_TLS", "none"),
        ])
        .unwrap();
        assert_eq!(
            cfg.transport,
            MailTransport::Smtp(SmtpConfig {
                host: "localhost".into(),
                port: 1025,
                tls: SmtpTls::None,
                auth: SmtpAuth::None,
            })
        );
    }

    #[test]
    fn gmail_app_password_defaults_to_starttls_587() {
        let cfg = parse(&[
            ("MAIL_FROM", "no-reply@erp.vn"),
            ("SMTP_HOST", "smtp.gmail.com"),
            ("SMTP_AUTH", "password"),
            ("SMTP_USERNAME", "no-reply@erp.vn"),
            ("SMTP_PASSWORD", "app-password"),
        ])
        .unwrap();
        let MailTransport::Smtp(smtp) = cfg.transport;
        assert_eq!((smtp.port, smtp.tls), (587, SmtpTls::StartTls));
        assert!(matches!(smtp.auth, SmtpAuth::Password { .. }));
        assert!(!format!("{:?}", smtp.auth).contains("app-password"));
    }

    #[test]
    fn password_auth_requires_username() {
        let err = parse(&[
            ("MAIL_FROM", "no-reply@erp.vn"),
            ("SMTP_HOST", "smtp.gmail.com"),
            ("SMTP_AUTH", "password"),
            ("SMTP_PASSWORD", "x"),
        ])
        .unwrap_err();
        assert!(
            matches!(err, ConfigError::Missing("SMTP_USERNAME")),
            "{err}"
        );
    }

    #[test]
    fn xoauth2_is_not_supported_yet() {
        let err = parse(&[
            ("MAIL_FROM", "no-reply@erp.vn"),
            ("SMTP_HOST", "smtp.gmail.com"),
            ("SMTP_AUTH", "xoauth2"),
        ])
        .unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::Unsupported {
                    key: "SMTP_AUTH",
                    ..
                }
            ),
            "{err}"
        );
    }
}
