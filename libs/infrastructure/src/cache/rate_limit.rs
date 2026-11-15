//! Bộ đếm rate limit trên Redis (fixed window, cửa sổ bắt đầu từ lần đếm đầu tiên).
//!
//! Khoá đang dùng (đặt ở tầng gọi):
//! - `rl:req:u:{user_id}` / `rl:req:ip:{ip}`: giới hạn toàn API (middleware).
//! - `rl:login:ei:{hash}` / `rl:login:e:{hash}` / `rl:login:ip:{ip}`: đăng nhập sai.
//!
//! Gỡ chặn thủ công: `redis-cli DEL rl:login:ip:<ip>` (hoặc khoá tương ứng).
//! Script nhiều key: với Redis Cluster các key phải cùng slot — hiện chạy Redis đơn.

use std::sync::LazyLock;

use domain::cache::{CacheError, RateCount, RateKey, RateLimiter};
use redis::{AsyncCommands, aio::ConnectionManager};

use crate::persistence::error::map_redis;

/// Với mỗi KEYS[i]: INCR; key mới hoặc mất TTL → EXPIRE ARGV[i]. Trả [count1, ttl1, count2, ttl2, ...].
static HIT: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r#"
        local out = {}
        for i, key in ipairs(KEYS) do
            local n = redis.call('INCR', key)
            local ttl = redis.call('TTL', key)
            if ttl < 0 then
                redis.call('EXPIRE', key, ARGV[i])
                ttl = tonumber(ARGV[i])
            end
            out[#out + 1] = n
            out[#out + 1] = ttl
        end
        return out
        "#,
    )
});

/// Với mỗi KEYS[i]: GET + TTL (không tăng). Key không tồn tại → count 0, ttl 0.
static PEEK: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r#"
        local out = {}
        for _, key in ipairs(KEYS) do
            local n = tonumber(redis.call('GET', key) or '0')
            local ttl = redis.call('TTL', key)
            if ttl < 0 then ttl = 0 end
            out[#out + 1] = n
            out[#out + 1] = ttl
        end
        return out
        "#,
    )
});

#[derive(Clone)]
pub struct RedisRateLimiter {
    conn: ConnectionManager,
}

impl RedisRateLimiter {
    pub fn new(conn: ConnectionManager) -> Self {
        Self { conn }
    }
}

fn pairs(flat: Vec<i64>) -> Vec<RateCount> {
    flat.as_chunks::<2>()
        .0
        .iter()
        .map(|[count, ttl]| RateCount {
            count: (*count).max(0) as u64,
            ttl_secs: (*ttl).max(0) as u64,
        })
        .collect()
}

impl RateLimiter for RedisRateLimiter {
    async fn hit(&self, keys: &[RateKey]) -> Result<Vec<RateCount>, CacheError> {
        if keys.is_empty() {
            return Ok(vec![]);
        }
        let mut conn = self.conn.clone();
        let mut invocation = HIT.prepare_invoke();
        for k in keys {
            invocation.key(&k.key).arg(k.window_secs.max(1));
        }
        let flat: Vec<i64> = invocation
            .invoke_async(&mut conn)
            .await
            .map_err(map_redis)?;
        Ok(pairs(flat))
    }

    async fn peek(&self, keys: &[String]) -> Result<Vec<RateCount>, CacheError> {
        if keys.is_empty() {
            return Ok(vec![]);
        }
        let mut conn = self.conn.clone();
        let mut invocation = PEEK.prepare_invoke();
        for k in keys {
            invocation.key(k);
        }
        let flat: Vec<i64> = invocation
            .invoke_async(&mut conn)
            .await
            .map_err(map_redis)?;
        Ok(pairs(flat))
    }

    async fn reset(&self, key: &str) -> Result<(), CacheError> {
        let mut conn = self.conn.clone();
        let _: () = conn.del(key).await.map_err(map_redis)?;
        Ok(())
    }
}
