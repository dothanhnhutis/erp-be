pub mod avatar;

/// Dựng URL công khai cho object trong bucket public: `{base}/{key}`.
/// Ghép lúc trả response (DB chỉ lưu key) → đổi domain CDN không phải sửa dữ liệu.
#[derive(Debug, Clone)]
pub struct PublicUrls {
    base: String,
}

impl PublicUrls {
    /// `base`: `STORAGE_PUBLIC_BASE_URL`, vd `https://cdn.example.com`.
    pub fn new(base: impl Into<String>) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_owned(),
        }
    }

    pub fn url(&self, key: &str) -> String {
        format!("{}/{key}", self.base)
    }
}
