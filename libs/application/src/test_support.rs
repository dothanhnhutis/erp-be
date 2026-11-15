//! Fake dùng chung cho unit test của các service.

use std::sync::Mutex;

use domain::cache::{CacheError, PermissionCache};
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
