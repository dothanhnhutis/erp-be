//! Nhận dạng tài liệu upload (MSDS, TDS...) từ nội dung file, không tin tên / `Content-Type`
//! client gửi. Chỉ nhận PDF và Word (.docx, .doc); từ chối file Word có macro.
//!
//! - PDF: bắt đầu bằng `%PDF-`.
//! - DOCX (ZIP): có entry `word/document.xml`; có `word/vbaProject.bin` = .docm (macro).
//! - DOC (OLE / Compound File): có stream `WordDocument`; có storage `Macros` = có macro.
//!   Excel / PowerPoint (cũng là OLE) không có `WordDocument` → bị từ chối.
//!
//! Tên entry trong ZIP không nén (header và central directory) nên tìm thẳng theo byte. Với OLE
//! thì dò các directory entry 128 byte (luôn nằm ở offset chia hết cho 128) thay vì đọc FAT.
//! Quét cả file (tới 20 MB) → gọi trong `spawn_blocking`.

/// Dung lượng tối đa của một tài liệu.
pub const MAX_DOCUMENT_BYTES: usize = 20 * 1024 * 1024;

const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
const OLE_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
/// Header OLE chiếm 512 byte đầu; directory entry nằm trong các sector sau đó.
const OLE_HEADER: usize = 512;
const OLE_DIR_ENTRY: usize = 128;
const OLE_STORAGE: u8 = 1;
const OLE_STREAM: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    Pdf,
    Docx,
    Doc,
}

impl DocumentKind {
    pub fn mime_type(self) -> &'static str {
        match self {
            DocumentKind::Pdf => "application/pdf",
            DocumentKind::Docx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            DocumentKind::Doc => "application/msword",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            DocumentKind::Pdf => "pdf",
            DocumentKind::Docx => "docx",
            DocumentKind::Doc => "doc",
        }
    }

    /// PDF xem ngay trên trình duyệt; Word thì tải về.
    pub fn opens_inline(self) -> bool {
        self == DocumentKind::Pdf
    }

    /// Theo MIME đã lưu trong `files.mime_type`.
    pub fn from_mime_type(mime: &str) -> Option<Self> {
        [DocumentKind::Pdf, DocumentKind::Docx, DocumentKind::Doc]
            .into_iter()
            .find(|k| k.mime_type() == mime)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DocumentError {
    #[error("Chỉ nhận file PDF hoặc Word (.docx, .doc)")]
    Unsupported,
    #[error("Không nhận file Word có macro; hãy lưu lại dạng .docx hoặc PDF")]
    HasMacros,
}

pub fn detect(bytes: &[u8]) -> Result<DocumentKind, DocumentError> {
    if bytes.starts_with(b"%PDF-") {
        return Ok(DocumentKind::Pdf);
    }
    if bytes.starts_with(ZIP_MAGIC) {
        if !contains(bytes, b"word/document.xml") {
            return Err(DocumentError::Unsupported);
        }
        if contains(bytes, b"word/vbaProject.bin") {
            return Err(DocumentError::HasMacros);
        }
        return Ok(DocumentKind::Docx);
    }
    if bytes.starts_with(OLE_MAGIC) {
        if !has_ole_entry(bytes, "WordDocument", OLE_STREAM) {
            return Err(DocumentError::Unsupported);
        }
        if has_ole_entry(bytes, "Macros", OLE_STORAGE) {
            return Err(DocumentError::HasMacros);
        }
        return Ok(DocumentKind::Doc);
    }
    Err(DocumentError::Unsupported)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Directory entry OLE: tên UTF-16LE (64 byte, đệm 0), độ dài tên tính byte kể cả ký tự kết
/// thúc (u16 ở offset 64), loại entry (offset 66).
fn has_ole_entry(bytes: &[u8], name: &str, kind: u8) -> bool {
    let mut encoded: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let name_len = (encoded.len() + 2) as u16;
    encoded.resize(64, 0);
    (OLE_HEADER..bytes.len().saturating_sub(OLE_DIR_ENTRY - 1))
        .step_by(OLE_DIR_ENTRY)
        .any(|off| {
            let entry = &bytes[off..off + OLE_DIR_ENTRY];
            entry[..64] == encoded[..]
                && u16::from_le_bytes([entry[64], entry[65]]) == name_len
                && entry[66] == kind
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// ZIP giả: chỉ cần magic + tên entry (detect không giải nén).
    pub(crate) fn docx(extra_entries: &[&str]) -> Vec<u8> {
        let mut out = b"PK\x03\x04\x14\x00\x00\x00[Content_Types].xml...".to_vec();
        for name in ["word/document.xml"].iter().chain(extra_entries) {
            out.extend_from_slice(b"PK\x03\x04\x14\x00");
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b"<xml/>");
        }
        out
    }

    /// File OLE giả: header 512 byte + 1 sector directory gồm các entry `(tên, loại)`.
    pub(crate) fn ole(entries: &[(&str, u8)]) -> Vec<u8> {
        let mut out = OLE_MAGIC.to_vec();
        out.resize(OLE_HEADER, 0);
        for (name, kind) in entries {
            let mut entry: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let len = (entry.len() + 2) as u16;
            entry.resize(64, 0);
            entry.extend_from_slice(&len.to_le_bytes());
            entry.push(*kind);
            entry.resize(OLE_DIR_ENTRY, 0);
            out.extend_from_slice(&entry);
        }
        out.resize(OLE_HEADER + 512, 0);
        out
    }

    #[test]
    fn accepts_pdf_docx_and_doc() {
        assert_eq!(detect(b"%PDF-1.7\n...").unwrap(), DocumentKind::Pdf);
        assert_eq!(
            detect(&docx(&["word/styles.xml"])).unwrap(),
            DocumentKind::Docx
        );
        let doc = ole(&[
            ("Root Entry", 5),
            ("WordDocument", OLE_STREAM),
            ("1Table", OLE_STREAM),
        ]);
        assert_eq!(detect(&doc).unwrap(), DocumentKind::Doc);
        for kind in [DocumentKind::Pdf, DocumentKind::Docx, DocumentKind::Doc] {
            assert_eq!(DocumentKind::from_mime_type(kind.mime_type()), Some(kind));
        }
        assert!(DocumentKind::Pdf.opens_inline() && !DocumentKind::Docx.opens_inline());
    }

    #[test]
    fn rejects_macros() {
        assert_eq!(
            detect(&docx(&["word/vbaProject.bin"])),
            Err(DocumentError::HasMacros)
        );
        let doc = ole(&[
            ("WordDocument", OLE_STREAM),
            ("Macros", OLE_STORAGE),
            ("VBA", OLE_STORAGE),
        ]);
        assert_eq!(detect(&doc), Err(DocumentError::HasMacros));
    }

    #[test]
    fn rejects_other_files() {
        // Excel (OLE không có WordDocument), xlsx / zip thường, ảnh, HTML, file rỗng.
        assert_eq!(
            detect(&ole(&[("Workbook", OLE_STREAM)])),
            Err(DocumentError::Unsupported)
        );
        assert_eq!(
            detect(b"PK\x03\x04\x14\x00xl/workbook.xml"),
            Err(DocumentError::Unsupported)
        );
        for bad in [
            &b"\x89PNG\r\n\x1a\n"[..],
            b"<html><script>",
            b"MZ\x90\x00",
            b"",
        ] {
            assert_eq!(detect(bad), Err(DocumentError::Unsupported));
        }
        // Chữ "WordDocument" nằm trong nội dung (không đúng cấu trúc entry) không được tính.
        let mut fake = OLE_MAGIC.to_vec();
        fake.resize(OLE_HEADER, 0);
        fake.extend("WordDocument".encode_utf16().flat_map(u16::to_le_bytes));
        fake.resize(OLE_HEADER + 512, 0);
        assert_eq!(detect(&fake), Err(DocumentError::Unsupported));
    }
}
