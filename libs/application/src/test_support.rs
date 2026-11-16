//! Fake dùng chung cho unit test của các service.

use std::{collections::HashMap, sync::Mutex};

use domain::cache::{CacheError, PermissionCache, RateCount, RateKey, RateLimiter};
use uuid::Uuid;

/// Ghi lại các lần xoá cache quyền để test kiểm tra.
#[derive(Default)]
pub struct FakePermCache {
    pub invalidated: Mutex<Vec<Uuid>>,
    pub bumps: Mutex<u32>,
}

impl FakePermCache {
    pub fn invalidated(&self) -> Vec<Uuid> {
        self.invalidated.lock().unwrap().clone()
    }

    pub fn bumps(&self) -> u32 {
        *self.bumps.lock().unwrap()
    }
}

impl PermissionCache for FakePermCache {
    async fn get(&self, _: Uuid) -> Result<(u64, Option<Vec<String>>), CacheError> {
        Ok((0, None))
    }

    async fn put(&self, _: u64, _: Uuid, _: &[String], _: u64) -> Result<(), CacheError> {
        Ok(())
    }

    async fn invalidate_user(&self, user_id: Uuid) -> Result<(), CacheError> {
        self.invalidated.lock().unwrap().push(user_id);
        Ok(())
    }

    async fn bump_version(&self) -> Result<(), CacheError> {
        *self.bumps.lock().unwrap() += 1;
        Ok(())
    }
}

/// Bộ đếm in-memory; TTL giả = window. `down` → mọi lệnh lỗi như Redis sập.
#[derive(Default)]
pub struct MemoryRateLimiter {
    pub counts: Mutex<HashMap<String, RateCount>>,
    pub down: bool,
}

fn unavailable() -> CacheError {
    CacheError::Unavailable(Box::new(std::io::Error::other("redis down")))
}

impl RateLimiter for MemoryRateLimiter {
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
