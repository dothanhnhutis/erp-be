pub mod avatar;
pub mod coa;
pub mod document;
pub mod item_image;
pub mod upload_image;
pub mod xml;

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

/// Tên file client gửi chỉ để tra cứu: bỏ đường dẫn, ký tự điều khiển; tối đa 255 ký tự.
/// Rỗng → `fallback`.
pub fn clean_file_name(name: Option<String>, fallback: &str) -> String {
    let name = name.unwrap_or_default();
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base.chars().filter(|c| !c.is_control()).take(255).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// Đuôi tài liệu / ảnh hay gặp: bị thay bằng đuôi đúng của nội dung (vd PDF đặt tên `.docx`,
/// COA chụp `.png` được lưu thành JPEG).
const DOCUMENT_EXTENSIONS: [&str; 10] = [
    "pdf", "doc", "docx", "docm", "dot", "dotx", "jpg", "jpeg", "png", "webp",
];

/// Phần tên không có đuôi tài liệu / ảnh (làm tiêu đề mặc định).
pub fn document_stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext))
            if !stem.trim().is_empty()
                && DOCUMENT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) =>
        {
            stem
        }
        _ => name,
    }
}

/// Tên file khi tải về: phần tên gốc + đuôi đúng với nội dung, tối đa 255 ký tự.
pub fn document_file_name(name: &str, extension: &str) -> String {
    let max_stem = 255 - extension.len() - 1;
    let stem: String = document_stem(name).chars().take(max_stem).collect();
    format!("{}.{extension}", stem.trim_end())
}

/// Header `Content-Disposition` (RFC 6266): `filename` ASCII cho trình duyệt cũ, `filename*`
/// UTF-8 cho tên tiếng Việt.
pub fn content_disposition(inline: bool, file_name: &str) -> String {
    let ascii: String = file_name
        .chars()
        .map(|c| {
            if (c.is_ascii_graphic() && c != '"' && c != '\\') || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for b in file_name.bytes() {
        // attr-char của RFC 5987; còn lại mã hoá %XX.
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    let kind = if inline { "inline" } else { "attachment" };
    format!("{kind}; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_is_reduced_to_a_safe_base_name() {
        assert_eq!(
            clean_file_name(Some("../../etc/passwd".into()), "f"),
            "passwd"
        );
        assert_eq!(
            clean_file_name(Some("a\u{0}b\r\n.png".into()), "f"),
            "ab.png"
        );
        assert_eq!(clean_file_name(Some("   ".into()), "avatar"), "avatar");
        assert_eq!(clean_file_name(None, "avatar"), "avatar");
        assert_eq!(
            clean_file_name(Some("x".repeat(300)), "f").chars().count(),
            255
        );
    }

    #[test]
    fn document_names_get_the_real_extension() {
        assert_eq!(document_stem("MSDS Glycerin.PDF"), "MSDS Glycerin");
        assert_eq!(document_stem("bao.cao.v2"), "bao.cao.v2");
        assert_eq!(document_stem(".pdf"), ".pdf");
        assert_eq!(document_file_name("MSDS.docx", "pdf"), "MSDS.pdf");
        assert_eq!(document_file_name("COA lô 1.PNG", "jpg"), "COA lô 1.jpg");
        assert_eq!(document_file_name("thanh phan", "docx"), "thanh phan.docx");
        assert_eq!(
            document_file_name(&"x".repeat(300), "pdf").chars().count(),
            255
        );
    }

    #[test]
    fn content_disposition_keeps_vietnamese_names_safely() {
        assert_eq!(
            content_disposition(true, "MSDS Nước \"RO\".pdf"),
            "inline; filename=\"MSDS N__c _RO_.pdf\"; \
             filename*=UTF-8''MSDS%20N%C6%B0%E1%BB%9Bc%20%22RO%22.pdf"
        );
        assert!(
            content_disposition(false, "a.docx").starts_with("attachment; filename=\"a.docx\"")
        );
        // Không có ký tự xuống dòng / ; lọt vào header.
        let h = content_disposition(false, "a\r\nX-Evil: 1;b.pdf");
        assert!(!h.contains('\r') && !h.contains('\n'), "{h}");
    }
}
