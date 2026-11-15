//! Chống dò mật khẩu khi đăng nhập: đếm lần SAI theo 3 lớp, đã chạm ngưỡng → 429 ngay
//! (không tra DB, không chạy argon2 — kể cả khi lần này nhập đúng mật khẩu).
//!
//! | Lớp            | Ngưỡng           | Chống                          |
//! |----------------|------------------|--------------------------------|
//! | email + IP     | 5 lần / 15 phút  | dò mật khẩu một tài khoản      |
//! | email (mọi IP) | 20 lần / 1 giờ   | dò phân tán từ nhiều IP        |
//! | IP (mọi email) | 50 lần / 15 phút | credential stuffing            |
//!
//! Đăng nhập thành công chỉ xoá bộ đếm email + IP: kẻ tấn công không "reset" được hai lớp
//! còn lại bằng cách đăng nhập tài khoản của chính nó. Email được hash trong tên khoá.
//! Redis lỗi → cho qua (ghi warn): argon2 vẫn làm mỗi lần thử tốn kém.
//! Gỡ chặn thủ công: `redis-cli DEL rl:login:ip:<ip>`.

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
    /// Số lần sai tối đa trong cửa sổ; chạm ngưỡng → chặn.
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

    /// Gọi TRƯỚC khi tra user. Lớp nào đã chạm ngưỡng → `TooManyRequests`
    /// (`retry_after` = TTL lớn nhất trong các lớp đang chặn).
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

    /// Một lần sai (email không tồn tại, sai mật khẩu, chưa kích hoạt): tăng cả 3 lớp.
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

    /// Đăng nhập thành công: chỉ xoá bộ đếm email + IP.
    pub async fn record_success(&self, email: &str, ip: &str) {
        let key = key(Scope::EmailIp, &normalize(email), ip);
        if let Err(e) = self.limiter.reset(&key).await {
            tracing::warn!("login throttle: không xoá được bộ đếm: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Mutex};

    use domain::cache::{CacheError, RateCount};

    use super::*;

    /// Bộ đếm in-memory; TTL giả = window. `down` → mọi lệnh lỗi như Redis sập.
    #[derive(Default)]
    struct Memory {
        counts: Mutex<HashMap<String, RateCount>>,
        down: bool,
    }

    fn unavailable() -> CacheError {
        CacheError::Unavailable(Box::new(std::io::Error::other("redis down")))
    }

    impl RateLimiter for Memory {
        async fn hit(&self, keys: &[RateKey]) -> Result<Vec<RateCount>, CacheError> {
            if self.down {
                return Err(unavailable());
            }
            let mut map = self.counts.lock().unwrap();
            Ok(keys
                .iter()
                .map(|k| {
                    let c = map.entry(k.key.clone()).or_insert(RateCount {
                        count: 0,
                        ttl_secs: k.window_secs,
                    });
                    c.count += 1;
                    *c
                })
                .collect())
        }
        async fn peek(&self, keys: &[String]) -> Result<Vec<RateCount>, CacheError> {
            if self.down {
                return Err(unavailable());
            }
            let map = self.counts.lock().unwrap();
            Ok(keys
                .iter()
                .map(|k| {
                    map.get(k).copied().unwrap_or(RateCount {
                        count: 0,
                        ttl_secs: 0,
                    })
                })
                .collect())
        }
        async fn reset(&self, key: &str) -> Result<(), CacheError> {
            self.counts.lock().unwrap().remove(key);
            Ok(())
        }
    }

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

        // Cùng email nhưng IP khác, và email khác cùng IP: chưa bị chặn.
        assert!(t.check("a@erp.vn", "2.2.2.2").await.is_ok());
        assert!(t.check("b@erp.vn", "1.1.1.1").await.is_ok());
    }

    #[tokio::test]
    async fn distributed_attack_on_one_email_is_capped() {
        let t = throttle();
        for i in 0..20 {
            fail(&t, "a@erp.vn", &format!("10.0.0.{i}"), 1).await;
        }
        // IP hoàn toàn mới vẫn bị chặn vì lớp email đã đủ 20 lần / giờ.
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
        // 4 lần sai nữa vẫn chưa bị chặn (bộ đếm email+IP đã về 0)...
        fail(&t, "a@erp.vn", "1.1.1.1", 4).await;
        assert!(t.check("a@erp.vn", "1.1.1.1").await.is_ok());

        // ...nhưng lớp email và IP vẫn giữ đủ 8 lần.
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
        assert!(keys.iter().all(|k| !k.to_lowercase().contains("secret.person")));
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
