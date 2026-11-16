use domain::repositories::AvatarRef;
use serde::Serialize;

use crate::media::PublicUrls;

/// Ảnh đại diện: URL công khai, đổi ảnh = URL mới (cache trình duyệt / CDN không bị lẫn).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AvatarResponse {
    /// Ảnh vuông 512px.
    pub url: String,
    /// Ảnh vuông 128px (danh sách, menu).
    pub thumbnail_url: String,
}

impl AvatarResponse {
    pub fn new(avatar: &AvatarRef, urls: &PublicUrls) -> Self {
        Self {
            url: urls.url(&avatar.main_key()),
            thumbnail_url: urls.url(&avatar.thumb_key()),
        }
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn urls_join_base_and_keys() {
        let avatar = AvatarRef {
            file_id: Uuid::nil(),
            destination: "avatars/u/f".into(),
        };
        let res = AvatarResponse::new(&avatar, &PublicUrls::new("https://cdn.example.com/"));
        assert_eq!(res.url, "https://cdn.example.com/avatars/u/f/512.jpg");
        assert_eq!(res.thumbnail_url, "https://cdn.example.com/avatars/u/f/128.jpg");
    }
}
