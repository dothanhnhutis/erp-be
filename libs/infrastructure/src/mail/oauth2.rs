use std::time::{Duration, Instant};

use domain::mail::MailError;
use reqwest::StatusCode;
use serde::Deserialize;
use shared::config::OAuth2Config;

const TOKEN_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_LIFETIME_SECS: u64 = 3600;
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct AccessToken {
    pub value: String,
    expires_at: Instant,
}

impl AccessToken {
    pub fn is_fresh(&self) -> bool {
        self.expires_at
            .checked_duration_since(Instant::now())
            .is_some_and(|left| left > EXPIRY_MARGIN)
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<u64>,
}

#[derive(Deserialize, Default)]
struct TokenError {
    error: Option<String>,
    error_description: Option<String>,
}

pub struct TokenClient {
    http: reqwest::Client,
    config: OAuth2Config,
}

impl TokenClient {
    pub fn new(config: OAuth2Config) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .timeout(TOKEN_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { http, config })
    }

    pub fn username(&self) -> &str {
        &self.config.username
    }

    pub async fn refresh(&self) -> Result<AccessToken, MailError> {
        let c = &self.config;
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("client_id", c.client_id.as_str()),
            ("client_secret", c.client_secret.as_str()),
            ("refresh_token", c.refresh_token.as_str()),
        ];
        if let Some(scope) = &c.scope {
            form.push(("scope", scope));
        }
        let requested_at = Instant::now();
        let response = self
            .http
            .post(&c.token_url)
            .form(&form)
            .send()
            .await
            .map_err(|e| MailError::Transient(format!("lấy access token OAuth2 lỗi: {e}")))?;
        let status = response.status();
        if !status.is_success() {
            let detail: TokenError = response.json().await.unwrap_or_default();
            return Err(rejected(status, &detail));
        }
        let token: TokenResponse = response.json().await.map_err(|e| {
            MailError::Transient(format!("phản hồi access token OAuth2 không hợp lệ: {e}"))
        })?;
        Ok(AccessToken {
            value: token.access_token,
            expires_at: requested_at
                + Duration::from_secs(token.expires_in.unwrap_or(DEFAULT_LIFETIME_SECS)),
        })
    }
}

fn rejected(status: StatusCode, detail: &TokenError) -> MailError {
    let message = format!(
        "máy chủ OAuth2 từ chối cấp access token ({status}): {} {}",
        detail.error.as_deref().unwrap_or("không rõ lý do"),
        detail.error_description.as_deref().unwrap_or_default()
    );
    let message = message.trim_end().to_owned();
    if status.is_client_error()
        && status != StatusCode::TOO_MANY_REQUESTS
        && status != StatusCode::REQUEST_TIMEOUT
    {
        MailError::Permanent(message)
    } else {
        MailError::Transient(message)
    }
}
