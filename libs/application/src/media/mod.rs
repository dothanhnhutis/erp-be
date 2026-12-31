pub mod avatar;
pub mod coa;
pub mod document;
pub mod einvoice;
pub mod item_image;
pub mod upload_image;
pub mod xml;

#[derive(Debug, Clone)]
pub struct PublicUrls {
    base: String,
}

impl PublicUrls {
    pub fn new(base: impl Into<String>) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_owned(),
        }
    }

    pub fn url(&self, key: &str) -> String {
        format!("{}/{key}", self.base)
    }
}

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

const DOCUMENT_EXTENSIONS: [&str; 11] = [
    "pdf", "doc", "docx", "docm", "dot", "dotx", "jpg", "jpeg", "png", "webp", "xml",
];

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

pub fn document_file_name(name: &str, extension: &str) -> String {
    let max_stem = 255 - extension.len() - 1;
    let stem: String = document_stem(name).chars().take(max_stem).collect();
    format!("{}.{extension}", stem.trim_end())
}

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
        let h = content_disposition(false, "a\r\nX-Evil: 1;b.pdf");
        assert!(!h.contains('\r') && !h.contains('\n'), "{h}");
    }
}
