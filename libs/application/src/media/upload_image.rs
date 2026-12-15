use std::io::Cursor;

use image::{
    DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, Rgb, RgbImage,
    codecs::jpeg::JpegEncoder, error::LimitErrorKind, imageops::FilterType,
};

pub const MIN_SIDE: u32 = 128;
pub const MAX_SIDE: u32 = 8000;
const MAX_DECODE_ALLOC: u64 = 192 * 1024 * 1024;
const JPEG_QUALITY: u8 = 85;
pub const CONTENT_TYPE: &str = "image/jpeg";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UploadImageError {
    #[error("Chỉ nhận ảnh JPG, PNG hoặc WebP")]
    UnsupportedFormat,
    #[error("Ảnh quá nhỏ, cần tối thiểu {MIN_SIDE}×{MIN_SIDE} px")]
    TooSmall,
    #[error("Ảnh quá lớn, tối đa {MAX_SIDE}×{MAX_SIDE} px")]
    TooLarge,
    #[error("File ảnh bị hỏng hoặc không đọc được")]
    Corrupt,
    #[error("Lỗi mã hoá ảnh: {0}")]
    Encode(String),
}

pub fn decode_untrusted(bytes: &[u8]) -> Result<DynamicImage, UploadImageError> {
    let format = image::guess_format(bytes).map_err(|_| UploadImageError::UnsupportedFormat)?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err(UploadImageError::UnsupportedFormat);
    }

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let orientation = decoder.orientation().map_err(decode_error)?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    img.apply_orientation(orientation);
    if img.width().min(img.height()) < MIN_SIDE {
        return Err(UploadImageError::TooSmall);
    }
    Ok(img)
}

fn decode_error(e: ImageError) -> UploadImageError {
    match e {
        ImageError::Limits(l)
            if matches!(
                l.kind(),
                LimitErrorKind::DimensionError | LimitErrorKind::InsufficientMemory
            ) =>
        {
            UploadImageError::TooLarge
        }
        ImageError::Unsupported(_) => UploadImageError::UnsupportedFormat,
        _ => UploadImageError::Corrupt,
    }
}

pub fn flatten_on_white(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let blend =
            |c: u8| ((u16::from(c) * u16::from(a) + 255 * (255 - u16::from(a))) / 255) as u8;
        Rgb([blend(r), blend(g), blend(b)])
    })
}

pub fn resize(img: &RgbImage, width: u32, height: u32) -> RgbImage {
    if img.dimensions() == (width, height) {
        return img.clone();
    }
    image::imageops::resize(img, width, height, FilterType::Lanczos3)
}

pub fn encode_jpeg(img: &RgbImage) -> Result<Vec<u8>, UploadImageError> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(img)
        .map_err(|e| UploadImageError::Encode(e.to_string()))?;
    Ok(out)
}
