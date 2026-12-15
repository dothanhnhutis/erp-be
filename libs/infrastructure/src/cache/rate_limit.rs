use std::sync::LazyLock;

use domain::cache::{CacheError, RateCount, RateKey, RateLimiter};
use redis::{AsyncCommands, aio::ConnectionManager};

use crate::persistence::error::map_redis;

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
