use chrono::{Duration, NaiveTime};
use ipnet::IpNet;
use jsonwebtoken::{DecodingKey, EncodingKey};
use std::{env, fmt, net::IpAddr, str::FromStr};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Dev,
    Test,
    Production,
}

impl AppEnv {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&env_lookup)
    }

    fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let raw = Lookup(get).opt("APP_ENV").unwrap_or_else(|| "dev".into());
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
    pub app_env: AppEnv,
    pub host: String,
    pub port: u16,
    pub log_filter: String,
    pub db_url: String,
    pub redis_url: String,
    pub access_token_name: String,
    pub access_token_ttl_secs: i64,
    pub refresh_token_name: String,
    pub refresh_token_ttl_secs: i64,
    pub max_refresh_token_ttl_secs: i64,
    pub jwt_enc: EncodingKey,
    pub jwt_dec: DecodingKey,
    pub session_cache_ttl_secs: i64,
    pub session_db_sync_secs: i64,
    pub cookie_secure: bool,
    pub cookie_domain: Option<String>,
    pub rate_limit_user_per_min: u32,
    pub rate_limit_anon_per_min: u32,
    pub trusted_proxies: Vec<IpNet>,
    pub cors_allowed_origins: Vec<String>,
    pub storage: StorageConfig,
    pub avatar_delete_delay_secs: u32,
    pub gr_over_receipt_pct: u32,
    pub vendor_invoice_price_tolerance_pct: u32,
    pub vendor_invoice_qty_tolerance_pct: u32,
    pub stock_alerts: StockAlertConfig,
    pub company: CompanyConfig,
    pub web_app_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompanyConfig {
    pub name: String,
    pub address: String,
    pub tax_code: String,
    pub phone: String,
}

impl CompanyConfig {
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Self {
        let env = Lookup(get);
        let text = |key| env.opt(key).unwrap_or_default();
        Self {
            name: text("COMPANY_NAME"),
            address: text("COMPANY_ADDRESS"),
            tax_code: text("COMPANY_TAX_CODE"),
            phone: text("COMPANY_PHONE"),
        }
    }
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

    #[error("cấu hình không an toàn: `{key}` {reason}")]
    Insecure {
        key: &'static str,
        reason: &'static str,
    },
}

pub fn required(key: &'static str) -> Result<String, ConfigError> {
    env::var(key).map_err(|e| match e {
        env::VarError::NotPresent => ConfigError::Missing(key),
        env::VarError::NotUnicode(_) => ConfigError::NotUnicode(key),
    })
}

pub const DATABASE_URL: &str = "DATABASE_URL";

const MIN_JWT_SECRET_BYTES: usize = 32;

pub fn database_url() -> Result<String, ConfigError> {
    required(DATABASE_URL)
}

fn percent(env: &Lookup<'_>, key: &'static str) -> Result<u32, ConfigError> {
    let value: u32 = env.parse_or(key, 0)?;
    if value > 100 {
        return Err(ConfigError::InvalidValue {
            key,
            value: value.to_string(),
        });
    }
    Ok(value)
}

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
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
            if scheme_ok && host_ok {
                Ok(origin.to_ascii_lowercase())
            } else {
                Err(invalid(s))
            }
        })
        .collect()
}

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
        Self::from_lookup(&env_lookup)
    }

    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let env = Lookup(get);
        let app_env = AppEnv::from_lookup(get)?;
        let cookie_secure = matches!(env.opt("COOKIE_SECURE").as_deref(), Some("1" | "true"));
        let jwt_secret = env.req("JWT_SECRET")?;
        if app_env.is_production() {
            if !cookie_secure {
                return Err(ConfigError::Insecure {
                    key: "COOKIE_SECURE",
                    reason: "phải là 1 khi APP_ENV=production",
                });
            }
            if jwt_secret.len() < MIN_JWT_SECRET_BYTES {
                return Err(ConfigError::Insecure {
                    key: "JWT_SECRET",
                    reason: "phải dài ít nhất 32 byte khi APP_ENV=production",
                });
            }
        }
        Ok(Self {
            app_env,
            host: env
                .opt("SERVER_HOST")
                .unwrap_or_else(|| "0.0.0.0".to_owned()),
            port: env.parse_or("SERVER_PORT", 4000)?,
            log_filter: env
                .opt("LOG_FILTER")
                .unwrap_or_else(|| "info,erp_api=debug,tower_http=debug,sqlx=warn".to_owned()),
            access_token_name: env.req("ACCESS_TOKEN_NAME")?,
            access_token_ttl_secs: env.parse_or("ACCESS_TOKEN_TTL_SECS", 900)?,
            refresh_token_name: env.req("REFRESH_TOKEN_NAME")?,
            refresh_token_ttl_secs: env.parse_or("REFRESH_TOKEN_TTL_SECS", 900)?,
            max_refresh_token_ttl_secs: env.parse_or("MAX_REFRESH_TOKEN_TTL_SECS", 900)?,
            jwt_enc: EncodingKey::from_secret(jwt_secret.as_bytes()),
            jwt_dec: DecodingKey::from_secret(jwt_secret.as_bytes()),
            session_cache_ttl_secs: env.parse_req("SESSION_CACHE_TTL_SECS")?,
            session_db_sync_secs: env.parse_req("SESSION_DB_SYNC_SECS")?,
            cookie_domain: env.opt("COOKIE_DOMAIN"),
            cookie_secure,
            rate_limit_user_per_min: env.parse_or("RATE_LIMIT_USER_PER_MIN", 600)?,
            rate_limit_anon_per_min: env.parse_or("RATE_LIMIT_ANON_PER_MIN", 120)?,
            trusted_proxies: parse_trusted_proxies(
                &env.opt("TRUSTED_PROXIES").unwrap_or_default(),
            )?,
            cors_allowed_origins: parse_cors_origins(
                &env.opt("CORS_ALLOWED_ORIGINS").unwrap_or_default(),
            )?,
            storage: StorageConfig::from_lookup(get)?,
            avatar_delete_delay_secs: env.parse_or("AVATAR_DELETE_DELAY_SECS", 3600)?,
            gr_over_receipt_pct: percent(&env, "GR_OVER_RECEIPT_PCT")?,
            vendor_invoice_price_tolerance_pct: percent(
                &env,
                "VENDOR_INVOICE_PRICE_TOLERANCE_PCT",
            )?,
            vendor_invoice_qty_tolerance_pct: percent(&env, "VENDOR_INVOICE_QTY_TOLERANCE_PCT")?,
            stock_alerts: StockAlertConfig::from_lookup(get)?,
            company: CompanyConfig::from_lookup(get),
            web_app_url: env
                .opt("WEB_APP_URL")
                .map(|u| u.trim_end_matches('/').to_owned())
                .filter(|u| !u.is_empty()),
            db_url: env.req(DATABASE_URL)?,
            redis_url: env.req("REDIS_URL")?,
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

    fn parse_req<T: FromStr>(&self, key: &'static str) -> Result<T, ConfigError> {
        let value = self.req(key)?;
        value
            .parse()
            .map_err(|_| ConfigError::InvalidValue { key, value })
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

#[derive(Clone)]
pub struct WorkerConfig {
    pub app_env: AppEnv,
    pub log_filter: String,
    pub database_url: String,
    pub rabbitmq_url: String,
    pub redis_url: String,
    pub web_app_url: String,
    pub activation_token_ttl: Duration,
    pub password_reset_token_ttl: Duration,
    pub mail: MailConfig,
    pub storage: StorageConfig,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StockAlertConfig {
    pub expiry_warning_days: u32,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleConfig {
    pub stock_alert_digest_at: NaiveTime,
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

#[derive(Clone, PartialEq, Eq)]
pub struct StorageConfig {
    pub endpoint: String,
    pub public_endpoint: Option<String>,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub public_bucket: String,
    pub public_base_url: String,
    pub private_bucket: String,
}

impl fmt::Debug for StorageConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageConfig")
            .field("endpoint", &self.endpoint)
            .field("public_endpoint", &self.public_endpoint)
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
        let http_url = |key: &'static str, value: String| -> Result<String, ConfigError> {
            if value.starts_with("http://") || value.starts_with("https://") {
                Ok(value.trim_end_matches('/').to_owned())
            } else {
                Err(ConfigError::InvalidValue { key, value })
            }
        };
        Ok(Self {
            endpoint: http_url("STORAGE_ENDPOINT", env.req("STORAGE_ENDPOINT")?)?,
            public_endpoint: env
                .opt("STORAGE_PUBLIC_ENDPOINT")
                .map(|value| http_url("STORAGE_PUBLIC_ENDPOINT", value))
                .transpose()?,
            region: env
                .opt("STORAGE_REGION")
                .unwrap_or_else(|| "auto".to_owned()),
            access_key_id: env.req("STORAGE_ACCESS_KEY_ID")?,
            secret_access_key: env.req("STORAGE_SECRET_ACCESS_KEY")?,
            public_bucket: env.req("STORAGE_PUBLIC_BUCKET")?,
            public_base_url: http_url(
                "STORAGE_PUBLIC_BASE_URL",
                env.req("STORAGE_PUBLIC_BASE_URL")?,
            )?,
            private_bucket: env
                .opt("STORAGE_PRIVATE_BUCKET")
                .unwrap_or_else(|| "erp-private".to_owned()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailConfig {
    pub from: String,
    pub transport: MailTransport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailTransport {
    Smtp(SmtpConfig),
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
    None,
    StartTls,
    Tls,
}

#[derive(Clone, PartialEq, Eq)]
pub enum SmtpAuth {
    None,
    Password { username: String, password: String },
    XOAuth2(OAuth2Config),
}

#[derive(Clone, PartialEq, Eq)]
pub struct OAuth2Config {
    pub username: String,
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    pub token_url: String,
    pub scope: Option<String>,
}

impl fmt::Debug for OAuth2Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuth2Config")
            .field("username", &self.username)
            .field("client_id", &self.client_id)
            .field("client_secret", &"***")
            .field("refresh_token", &"***")
            .field("token_url", &self.token_url)
            .field("scope", &self.scope)
            .finish()
    }
}

const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

impl fmt::Debug for SmtpAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SmtpAuth::None => f.write_str("None"),
            SmtpAuth::Password { username, .. } => f
                .debug_struct("Password")
                .field("username", username)
                .field("password", &"***")
                .finish(),
            SmtpAuth::XOAuth2(config) => f.debug_tuple("XOAuth2").field(config).finish(),
        }
    }
}

impl MailConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&env_lookup)
    }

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
            let token_url = env
                .opt("SMTP_OAUTH_TOKEN_URL")
                .unwrap_or_else(|| GOOGLE_TOKEN_URL.to_owned());
            if !token_url.starts_with("https://") && tls != SmtpTls::None {
                return Err(ConfigError::InvalidValue {
                    key: "SMTP_OAUTH_TOKEN_URL",
                    value: token_url,
                });
            }
            SmtpAuth::XOAuth2(OAuth2Config {
                username: env.req("SMTP_USERNAME")?,
                client_id: env.req("SMTP_OAUTH_CLIENT_ID")?,
                client_secret: env.req("SMTP_OAUTH_CLIENT_SECRET")?,
                refresh_token: env.req("SMTP_OAUTH_REFRESH_TOKEN")?,
                token_url,
                scope: env.opt("SMTP_OAUTH_SCOPE"),
            })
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
    fn storage_public_endpoint_is_optional_and_checked() {
        assert_eq!(storage(&STORAGE_OK).unwrap().public_endpoint, None);

        let mut pairs = STORAGE_OK.to_vec();
        pairs.push(("STORAGE_PUBLIC_ENDPOINT", "https://erp.example.com/"));
        assert_eq!(
            storage(&pairs).unwrap().public_endpoint.as_deref(),
            Some("https://erp.example.com")
        );

        pairs.pop();
        pairs.push(("STORAGE_PUBLIC_ENDPOINT", "erp.example.com"));
        assert!(matches!(
            storage(&pairs),
            Err(ConfigError::InvalidValue {
                key: "STORAGE_PUBLIC_ENDPOINT",
                ..
            })
        ));
    }

    #[test]
    fn storage_rejects_missing_or_non_http_values() {
        let mut pairs = STORAGE_OK.to_vec();
        pairs.retain(|(k, _)| *k != "STORAGE_PUBLIC_BUCKET");
        assert!(matches!(
            storage(&pairs),
            Err(ConfigError::Missing("STORAGE_PUBLIC_BUCKET"))
        ));

        let mut pairs = STORAGE_OK.to_vec();
        pairs[4] = ("STORAGE_PUBLIC_BASE_URL", "cdn.example.com");
        assert!(matches!(
            storage(&pairs),
            Err(ConfigError::InvalidValue {
                key: "STORAGE_PUBLIC_BASE_URL",
                ..
            })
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
    fn company_info_is_optional_and_trimmed() {
        assert_eq!(
            CompanyConfig::from_lookup(&lookup(&[])),
            CompanyConfig::default()
        );
        let company = CompanyConfig::from_lookup(&lookup(&[
            ("COMPANY_NAME", " Công ty A "),
            ("COMPANY_TAX_CODE", "0312345678"),
        ]));
        assert_eq!(company.name, "Công ty A");
        assert_eq!(company.tax_code, "0312345678");
        assert_eq!(company.address, "");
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
        let origins = parse_cors_origins(
            " http://localhost:3000/, https://ERP.example.com ,tauri://localhost,",
        )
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
                    Err(ConfigError::InvalidValue {
                        key: "CORS_ALLOWED_ORIGINS",
                        ..
                    })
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

    const XOAUTH2_OK: [(&str, &str); 7] = [
        ("MAIL_FROM", "no-reply@erp.vn"),
        ("SMTP_HOST", "smtp.gmail.com"),
        ("SMTP_AUTH", "xoauth2"),
        ("SMTP_USERNAME", "no-reply@erp.vn"),
        ("SMTP_OAUTH_CLIENT_ID", "client-1"),
        ("SMTP_OAUTH_CLIENT_SECRET", "bi-mat-1"),
        ("SMTP_OAUTH_REFRESH_TOKEN", "bi-mat-2"),
    ];

    #[test]
    fn xoauth2_defaults_to_google_and_hides_secrets() {
        let cfg = parse(&XOAUTH2_OK).unwrap();
        let MailTransport::Smtp(smtp) = cfg.transport;
        assert_eq!((smtp.port, smtp.tls), (587, SmtpTls::StartTls));
        let SmtpAuth::XOAuth2(oauth) = &smtp.auth else {
            panic!("{:?}", smtp.auth);
        };
        assert_eq!(oauth.token_url, GOOGLE_TOKEN_URL);
        assert_eq!(oauth.scope, None);
        assert_eq!(oauth.refresh_token, "bi-mat-2");
        let dbg = format!("{smtp:?}");
        assert!(!dbg.contains("bi-mat") && dbg.contains("client-1"), "{dbg}");
    }

    #[test]
    fn xoauth2_requires_every_credential_and_https() {
        for key in [
            "SMTP_USERNAME",
            "SMTP_OAUTH_CLIENT_ID",
            "SMTP_OAUTH_CLIENT_SECRET",
            "SMTP_OAUTH_REFRESH_TOKEN",
        ] {
            let mut pairs = XOAUTH2_OK.to_vec();
            pairs.retain(|(k, _)| *k != key);
            assert!(
                matches!(parse(&pairs), Err(ConfigError::Missing(k)) if k == key),
                "{key}"
            );
        }
        let mut pairs = XOAUTH2_OK.to_vec();
        pairs.push(("SMTP_OAUTH_TOKEN_URL", "http://login.example.com/token"));
        assert!(matches!(
            parse(&pairs),
            Err(ConfigError::InvalidValue {
                key: "SMTP_OAUTH_TOKEN_URL",
                ..
            })
        ));
    }

    const APP_OK: [(&str, &str); 14] = [
        ("APP_ENV", "production"),
        ("COOKIE_SECURE", "1"),
        ("JWT_SECRET", "0123456789abcdef0123456789abcdef"),
        ("ACCESS_TOKEN_NAME", "access_token"),
        ("REFRESH_TOKEN_NAME", "refresh_token"),
        ("SESSION_CACHE_TTL_SECS", "60"),
        ("SESSION_DB_SYNC_SECS", "60"),
        ("DATABASE_URL", "postgres://localhost/erp"),
        ("REDIS_URL", "redis://localhost"),
        STORAGE_OK[0],
        STORAGE_OK[1],
        STORAGE_OK[2],
        STORAGE_OK[3],
        STORAGE_OK[4],
    ];

    fn app(changes: &[(&str, &str)]) -> Result<AppConfig, ConfigError> {
        let mut pairs = APP_OK.to_vec();
        pairs.extend(changes);
        AppConfig::from_lookup(&lookup(&pairs))
    }

    #[test]
    fn production_rejects_insecure_cookie_and_short_jwt_secret() {
        assert!(app(&[]).unwrap().cookie_secure);
        for (key, value) in [
            ("COOKIE_SECURE", "0"),
            ("COOKIE_SECURE", ""),
            ("JWT_SECRET", "0123456789abcdef0123456789abcde"),
        ] {
            assert!(
                matches!(app(&[(key, value)]), Err(ConfigError::Insecure { key: k, .. }) if k == key),
                "{key}={value}"
            );
            assert!(app(&[("APP_ENV", "dev"), (key, value)]).is_ok());
        }
    }

    #[test]
    fn percent_settings_stop_at_one_hundred() {
        let pct = |v: &str| {
            app(&[("VENDOR_INVOICE_PRICE_TOLERANCE_PCT", v)])
                .map(|c| c.vendor_invoice_price_tolerance_pct)
        };
        assert_eq!(pct("100").unwrap(), 100);
        assert!(pct("101").is_err() && pct("-1").is_err());
    }
}
