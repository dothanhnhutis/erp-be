//! Nhận file COA (Certificate of Analysis) của lô NCC: chỉ tin nội dung, không tin tên /
//! `Content-Type` client gửi.
//!
//! - PDF (bắt đầu bằng `%PDF-`): giữ nguyên.
//! - Ảnh chụp / scan (JPEG / PNG / WebP): qua phần nhận ảnh chung ([`super::upload_image`]) rồi
//!   mã hoá lại JPEG, cạnh dài ≤ [`COA_IMAGE_MAX_SIDE`] (đủ đọc chữ nhỏ trên COA) → không còn
//!   EXIF / GPS, không thể là file "polyglot".
//!
//! CPU-bound → gọi trong `spawn_blocking`.

use super::{
    item_image::fit,
    upload_image::{UploadImageError, decode_untrusted, encode_jpeg, flatten_on_white},
};

/// Dung lượng tối đa của file COA gửi lên.
pub const MAX_COA_BYTES: usize = 20 * 1024 * 1024;
/// Cạnh dài tối đa của ảnh COA sau khi mã hoá lại.
pub const COA_IMAGE_MAX_SIDE: u32 = 3000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoaKind {
    Pdf,
    Jpeg,
}

impl CoaKind {
    pub fn mime_type(self) -> &'static str {
        match self {
            CoaKind::Pdf => "application/pdf",
            CoaKind::Jpeg => "image/jpeg",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            CoaKind::Pdf => "pdf",
            CoaKind::Jpeg => "jpg",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoaError {
    #[error("COA chỉ nhận file PDF hoặc ảnh JPG, PNG, WebP")]
    Unsupported,
    #[error(transparent)]
    Image(UploadImageError),
}

/// Trả về loại + nội dung sẽ lưu.
pub fn process(bytes: Vec<u8>) -> Result<(CoaKind, Vec<u8>), CoaError> {
    if bytes.starts_with(b"%PDF-") {
        return Ok((CoaKind::Pdf, bytes));
    }
    let img = decode_untrusted(&bytes).map_err(|e| match e {
        UploadImageError::UnsupportedFormat => CoaError::Unsupported,
        other => CoaError::Image(other),
    })?;
    let flat = fit(&flatten_on_white(&img), COA_IMAGE_MAX_SIDE);
    Ok((CoaKind::Jpeg, encode_jpeg(&flat).map_err(CoaError::Image)?))
}

#[cfg(test)]
mod tests {
    use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};

    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(width, height, Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&img, width, height, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    #[test]
    fn keeps_pdf_and_reencodes_images_as_bounded_jpeg() {
        let pdf = b"%PDF-1.7\n...".to_vec();
        assert_eq!(process(pdf.clone()).unwrap(), (CoaKind::Pdf, pdf));

        let (kind, jpeg) = process(png(4000, 200)).unwrap();
        assert_eq!(kind, CoaKind::Jpeg);
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (3000, 150));
    }

    #[test]
    fn rejects_other_files() {
        assert_eq!(
            process(b"PK\x03\x04word/document.xml".to_vec()),
            Err(CoaError::Unsupported)
        );
        assert_eq!(process(Vec::new()), Err(CoaError::Unsupported));
        assert!(matches!(
            process(png(50, 50)),
            Err(CoaError::Image(UploadImageError::TooSmall))
        ));
    }
}
