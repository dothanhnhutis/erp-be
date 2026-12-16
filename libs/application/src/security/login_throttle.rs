use domain::cache::{RateKey, RateLimiter};

use crate::{errors::AppError, security::tokens::hash_secret};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    EmailIp,
    Email,
    Ip,
}

#[derive(Debug, Clone, Copy)]
pub struct LoginRule {
    scope: Scope,
    pub limit: u64,
    pub window_secs: u64,
}

pub const LOGIN_RULES: [LoginRule; 3] = [
    LoginRule {
        scope: Scope::EmailIp,
        limit: 5,
        window_secs: 15 * 60,
    },
    LoginRule {
        scope: Scope::Email,
        limit: 20,
        window_secs: 60 * 60,
    },
    LoginRule {
        scope: Scope::Ip,
        limit: 50,
        window_secs: 15 * 60,
    },
];

fn key(scope: Scope, email: &str, ip: &str) -> String {
    match scope {
        Scope::EmailIp => format!("rl:login:ei:{}", hash_secret(&format!("{email}|{ip}"))),
        Scope::Email => format!("rl:login:e:{}", hash_secret(email)),
        Scope::Ip => format!("rl:login:ip:{ip}"),
    }
}

fn normalize(email: &str) -> String {
    email.trim().to_lowercase()
}

pub struct LoginThrottle<RL: RateLimiter> {
    limiter: RL,
}

impl<RL: RateLimiter> LoginThrottle<RL> {
    pub fn new(limiter: RL) -> Self {
        Self { limiter }
    }

    fn keys(email: &str, ip: &str) -> Vec<String> {
        let email = normalize(email);
        LOGIN_RULES
            .iter()
            .map(|r| key(r.scope, &email, ip))
            .collect()
    }

    pub async fn check(&self, email: &str, ip: &str) -> Result<(), AppError> {
        let counts = match self.limiter.peek(&Self::keys(email, ip)).await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("login throttle: không đọc được bộ đếm, cho qua: {e}");
                return Ok(());
            }
        };
        let retry_after = LOGIN_RULES
            .iter()
            .zip(&counts)
            .filter(|(rule, c)| c.count >= rule.limit)
            .map(|(_, c)| c.ttl_secs.max(1))
            .max();
        match retry_after {
            None => Ok(()),
            Some(secs) => {
                tracing::info!(%ip, retry_after_secs = secs, "chặn đăng nhập: sai quá nhiều lần");
                Err(AppError::TooManyRequests {
                    message: format!(
                        "Bạn đã đăng nhập sai quá nhiều lần, vui lòng thử lại sau {} phút",
                        secs.div_ceil(60)
                    ),
                    retry_after_secs: secs,
                })
            }
        }
    }

    pub async fn record_failure(&self, email: &str, ip: &str) {
        let keys: Vec<RateKey> = Self::keys(email, ip)
            .into_iter()
            .zip(LOGIN_RULES)
            .map(|(key, rule)| RateKey {
                key,
                window_secs: rule.window_secs,
            })
            .collect();
        if let Err(e) = self.limiter.hit(&keys).await {
            tracing::warn!("login throttle: không ghi được lần sai: {e}");
        }
    }

    pub async fn record_success(&self, email: &str, ip: &str) {
        let key = key(Scope::EmailIp, &normalize(email), ip);
        if let Err(e) = self.limiter.reset(&key).await {
            tracing::warn!("login throttle: không xoá được bộ đếm: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::MemoryRateLimiter as Memory;

    fn throttle() -> LoginThrottle<Memory> {
        LoginThrottle::new(Memory::default())
    }

    async fn fail(t: &LoginThrottle<Memory>, email: &str, ip: &str, times: usize) {
        for _ in 0..times {
            t.record_failure(email, ip).await;
        }
    }

    fn retry_after(err: AppError) -> u64 {
        match err {
            AppError::TooManyRequests {
                retry_after_secs, ..
            } => retry_after_secs,
            other => panic!("cần TooManyRequests, nhận {other:?}"),
        }
    }

    #[tokio::test]
    async fn five_failures_from_same_ip_block_that_account() {
        let t = throttle();
        fail(&t, "a@erp.vn", "1.1.1.1", 4).await;
        assert!(t.check("a@erp.vn", "1.1.1.1").await.is_ok());

        fail(&t, "a@erp.vn", "1.1.1.1", 1).await;
        let err = t.check("A@ERP.vn ", "1.1.1.1").await.unwrap_err();
        assert_eq!(retry_after(err), 15 * 60);

        assert!(t.check("a@erp.vn", "2.2.2.2").await.is_ok());
        assert!(t.check("b@erp.vn", "1.1.1.1").await.is_ok());
    }

    #[tokio::test]
    async fn distributed_attack_on_one_email_is_capped() {
        let t = throttle();
        for i in 0..20 {
            fail(&t, "a@erp.vn", &format!("10.0.0.{i}"), 1).await;
        }
        let err = t.check("a@erp.vn", "9.9.9.9").await.unwrap_err();
        assert_eq!(retry_after(err), 60 * 60);
    }

    #[tokio::test]
    async fn credential_stuffing_from_one_ip_is_capped() {
        let t = throttle();
        for i in 0..50 {
            fail(&t, &format!("u{i}@erp.vn"), "6.6.6.6", 1).await;
        }
        assert!(t.check("new@erp.vn", "6.6.6.6").await.is_err());
        assert!(t.check("new@erp.vn", "7.7.7.7").await.is_ok());
    }

    #[tokio::test]
    async fn success_clears_only_email_ip_counter() {
        let t = throttle();
        fail(&t, "a@erp.vn", "1.1.1.1", 4).await;
        t.record_success("a@erp.vn", "1.1.1.1").await;
        fail(&t, "a@erp.vn", "1.1.1.1", 4).await;
        assert!(t.check("a@erp.vn", "1.1.1.1").await.is_ok());

        let keys = LoginThrottle::<Memory>::keys("a@erp.vn", "1.1.1.1");
        let counts = t.limiter.peek(&keys).await.unwrap();
        assert_eq!(
            counts.iter().map(|c| c.count).collect::<Vec<_>>(),
            [4, 8, 8]
        );
    }

    #[tokio::test]
    async fn keys_hide_email() {
        let keys = LoginThrottle::<Memory>::keys("Secret.Person@erp.vn", "1.1.1.1");
        assert!(
            keys.iter()
                .all(|k| !k.to_lowercase().contains("secret.person"))
        );
        assert_eq!(keys[2], "rl:login:ip:1.1.1.1");
    }

    #[tokio::test]
    async fn redis_down_lets_login_through() {
        let t = LoginThrottle::new(Memory {
            down: true,
            ..Default::default()
        });
        t.record_failure("a@erp.vn", "1.1.1.1").await;
        assert!(t.check("a@erp.vn", "1.1.1.1").await.is_ok());
    }
}
