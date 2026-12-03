//! Nhận file XML hoá đơn điện tử: chỉ lưu để tải lại, không phân tích. Vẫn chặn những gì có thể
//! gây hại khi một công cụ khác mở file: DTD / thực thể (XXE, "billion laughs").
//!
//! - Tối đa [`MAX_XML_BYTES`]; UTF-8 hợp lệ (BOM được bỏ qua); ký tự đầu (sau khoảng trắng)
//!   là `<`.
//! - Không có `<!DOCTYPE` / `<!ENTITY` (không phân biệt hoa thường).

/// Dung lượng tối đa của file XML gửi lên.
pub const MAX_XML_BYTES: usize = 5 * 1024 * 1024;
pub const XML_MIME_TYPE: &str = "application/xml";
pub const XML_EXTENSION: &str = "xml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum XmlError {
    #[error("File XML tối đa 5 MB")]
    TooLarge,
    #[error("File không phải XML (UTF-8, bắt đầu bằng thẻ)")]
    NotXml,
    #[error("File XML không được chứa khai báo DOCTYPE / ENTITY")]
    Doctype,
}

/// Kiểm tra rồi trả lại nguyên nội dung sẽ lưu.
pub fn check(bytes: Vec<u8>) -> Result<Vec<u8>, XmlError> {
    if bytes.len() > MAX_XML_BYTES {
        return Err(XmlError::TooLarge);
    }
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let text = std::str::from_utf8(body).map_err(|_| XmlError::NotXml)?;
    if !text.trim_start().starts_with('<') {
        return Err(XmlError::NotXml);
    }
    let upper = text.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return Err(XmlError::Doctype);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_xml_with_bom() {
        let xml = b"\xEF\xBB\xBF\n<?xml version=\"1.0\" encoding=\"UTF-8\"?><HDon><DLHDon/></HDon>";
        assert_eq!(check(xml.to_vec()).unwrap(), xml.to_vec());
    }

    #[test]
    fn rejects_non_xml_doctype_and_oversize() {
        assert_eq!(check(b"%PDF-1.7".to_vec()), Err(XmlError::NotXml));
        assert_eq!(check(vec![0xff, 0xfe, b'<']), Err(XmlError::NotXml));
        assert_eq!(
            check(b"<?xml version=\"1.0\"?><!doctype x [<!entity a \"b\">]><x>&a;</x>".to_vec()),
            Err(XmlError::Doctype)
        );
        assert_eq!(
            check(b"<x><!ENTITY a SYSTEM \"file:///etc/passwd\"></x>".to_vec()),
            Err(XmlError::Doctype)
        );
        let mut big = b"<x>".to_vec();
        big.resize(MAX_XML_BYTES + 1, b' ');
        assert_eq!(check(big), Err(XmlError::TooLarge));
    }
}
