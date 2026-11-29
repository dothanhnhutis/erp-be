//! Xử lý ảnh hàng hoá upload: phần nhận ảnh chung ở [`super::upload_image`] (magic bytes,
//! `Limits`, EXIF, nền trắng, JPEG). Không cắt: giữ tỉ lệ, thu nhỏ theo cạnh dài, không phóng to.
//! CPU-bound → gọi trong `spawn_blocking`.

use image::RgbImage;

pub use super::upload_image::{CONTENT_TYPE, UploadImageError as ItemImageError};
use super::upload_image::{decode_untrusted, encode_jpeg, flatten_on_white, resize};

/// Cạnh dài tối đa của ảnh chính (trang chi tiết, phóng to).
pub const MAIN_MAX_SIDE: u32 = 1600;
/// Cạnh dài tối đa của ảnh nhỏ (danh sách).
pub const THUMB_MAX_SIDE: u32 = 400;

/// Hai bản JPEG cùng tỉ lệ với ảnh gốc.
#[derive(Debug, Clone)]
pub struct ProcessedItemImage {
    pub main: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub thumb: Vec<u8>,
}

pub fn process(bytes: &[u8]) -> Result<ProcessedItemImage, ItemImageError> {
    let flat = flatten_on_white(&decode_untrusted(bytes)?);
    let main = fit(&flat, MAIN_MAX_SIDE);
    let thumb = fit(&main, THUMB_MAX_SIDE);
    Ok(ProcessedItemImage {
        width: main.width(),
        height: main.height(),
        main: encode_jpeg(&main)?,
        thumb: encode_jpeg(&thumb)?,
    })
}

/// Thu nhỏ để cạnh dài ≤ `max_side`, giữ tỉ lệ (cạnh ngắn ít nhất 1 px).
pub(crate) fn fit(img: &RgbImage, max_side: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    let long = w.max(h);
    if long <= max_side {
        return img.clone();
    }
    let scale = |side: u32| {
        ((u64::from(side) * u64::from(max_side) + u64::from(long) / 2) / u64::from(long)).max(1)
            as u32
    };
    resize(img, scale(w), scale(h))
}

#[cfg(test)]
mod tests {
    use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};

    use super::*;

    fn png(img: &RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(
                img,
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        out
    }

    fn dims(jpeg: &[u8]) -> (u32, u32) {
        assert_eq!(image::guess_format(jpeg).unwrap(), image::ImageFormat::Jpeg);
        image::load_from_memory(jpeg)
            .unwrap()
            .to_rgb8()
            .dimensions()
    }

    #[test]
    fn keeps_aspect_ratio_and_shrinks_by_long_side() {
        // 3200×1200 (8:3) → chính 1600×600, nhỏ 400×150.
        let out = process(&png(&RgbaImage::from_pixel(
            3200,
            1200,
            Rgba([0, 90, 200, 255]),
        )))
        .unwrap();
        assert_eq!((out.width, out.height), (1600, 600));
        assert_eq!(dims(&out.main), (1600, 600));
        assert_eq!(dims(&out.thumb), (400, 150));
        // Ảnh dọc.
        let out = process(&png(&RgbaImage::from_pixel(300, 900, Rgba([0, 0, 0, 255])))).unwrap();
        assert_eq!((out.width, out.height), (300, 900));
        assert_eq!(dims(&out.thumb), (133, 400));
    }

    #[test]
    fn small_images_are_not_enlarged_and_exif_is_gone() {
        let out = process(&png(&RgbaImage::from_pixel(
            200,
            150,
            Rgba([255, 0, 0, 128]),
        )))
        .unwrap();
        assert_eq!((out.width, out.height), (200, 150));
        assert_eq!(dims(&out.thumb), (200, 150));
        assert!(!out.main.windows(4).any(|w| w == b"Exif"));
        // Nền trong suốt một nửa → phủ trắng: đỏ nhạt, không phải đỏ sẫm.
        let px = *image::load_from_memory(&out.main)
            .unwrap()
            .to_rgb8()
            .get_pixel(10, 10);
        assert!(px.0[1] > 100 && px.0[2] > 100, "{px:?}");
    }

    #[test]
    fn rejects_tiny_and_non_images() {
        let tiny = png(&RgbaImage::from_pixel(1000, 100, Rgba([0, 0, 0, 255])));
        assert_eq!(process(&tiny).unwrap_err(), ItemImageError::TooSmall);
        assert_eq!(
            process(b"%PDF-1.7").unwrap_err(),
            ItemImageError::UnsupportedFormat
        );
    }
}
