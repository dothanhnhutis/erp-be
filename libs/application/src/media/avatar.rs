//! Xử lý ảnh avatar upload: phần nhận ảnh chung ở [`super::upload_image`] (magic bytes, `Limits`,
//! EXIF, nền trắng, JPEG); ở đây cắt vuông ở giữa rồi resize 2 cỡ.
//! CPU-bound → gọi trong `spawn_blocking`.

pub use super::upload_image::{
    CONTENT_TYPE, MAX_SIDE, MIN_SIDE, UploadImageError as AvatarImageError,
};
use super::upload_image::{decode_untrusted, encode_jpeg, flatten_on_white, resize};

/// Cạnh ảnh chính (hồ sơ, trang chi tiết).
pub const MAIN_SIZE: u32 = 512;
/// Cạnh ảnh nhỏ (danh sách, menu).
pub const THUMB_SIZE: u32 = 128;

/// Hai bản JPEG vuông đã xử lý.
#[derive(Debug, Clone)]
pub struct ProcessedAvatar {
    pub main: Vec<u8>,
    /// Cạnh ảnh chính (= `MAIN_SIZE`, hoặc nhỏ hơn nếu ảnh gốc nhỏ — không phóng to).
    pub main_side: u32,
    pub thumb: Vec<u8>,
}

pub fn process(bytes: &[u8]) -> Result<ProcessedAvatar, AvatarImageError> {
    let img = decode_untrusted(bytes)?;
    let side = img.width().min(img.height());
    let square = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    let flat = flatten_on_white(&square);

    let main_side = side.min(MAIN_SIZE);
    let main = resize(&flat, main_side, main_side);
    let thumb_side = side.min(THUMB_SIZE);
    let thumb = resize(&main, thumb_side, thumb_side);
    Ok(ProcessedAvatar {
        main: encode_jpeg(&main)?,
        main_side,
        thumb: encode_jpeg(&thumb)?,
    })
}

#[cfg(test)]
mod tests {
    use image::{
        ImageEncoder, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage,
        codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder},
    };

    use super::*;

    fn png(img: &RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(img, img.width(), img.height(), image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    fn decode(jpeg: &[u8]) -> RgbImage {
        assert_eq!(image::guess_format(jpeg).unwrap(), ImageFormat::Jpeg);
        image::load_from_memory(jpeg).unwrap().to_rgb8()
    }

    fn near(px: &Rgb<u8>, want: [u8; 3]) -> bool {
        px.0.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 12)
    }

    /// JPEG `w`×`h`: nửa trái đỏ, nửa phải xanh dương, kèm EXIF orientation (+ chuỗi giả GPS).
    fn jpeg_with_exif(w: u32, h: u32, orientation: u16) -> Vec<u8> {
        let img = RgbImage::from_fn(w, h, |x, _| if x < w / 2 { Rgb([255, 0, 0]) } else { Rgb([0, 0, 255]) });
        let mut plain = Vec::new();
        JpegEncoder::new_with_quality(&mut plain, 95).encode_image(&img).unwrap();

        // TIFF big-endian, 1 entry: Orientation (0x0112, SHORT, 1, value); kèm chuỗi giả GPS.
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        exif.extend_from_slice(&orientation.to_be_bytes());
        exif.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        exif.extend_from_slice(b"GPS 10.7769N 106.7009E");
        let mut app1 = vec![0xFF, 0xE1];
        app1.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        app1.extend_from_slice(&exif);

        let mut out = plain[..2].to_vec(); // SOI
        out.extend_from_slice(&app1);
        out.extend_from_slice(&plain[2..]);
        out
    }

    #[test]
    fn transparent_png_becomes_white_square_jpegs() {
        // 1000×600: viền trong suốt, giữa đỏ đặc.
        let img = RgbaImage::from_fn(1000, 600, |x, y| {
            if (300..700).contains(&x) && (100..500).contains(&y) {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 0, 0])
            }
        });
        let out = process(&png(&img)).unwrap();
        assert_eq!(out.main_side, MAIN_SIZE);

        let main = decode(&out.main);
        let thumb = decode(&out.thumb);
        assert_eq!(main.dimensions(), (MAIN_SIZE, MAIN_SIZE));
        assert_eq!(thumb.dimensions(), (THUMB_SIZE, THUMB_SIZE));
        // Cắt vuông ở giữa (600×600 từ x=200): góc là nền trong suốt → trắng, tâm đỏ.
        assert!(near(main.get_pixel(2, 2), [255, 255, 255]), "{:?}", main.get_pixel(2, 2));
        assert!(near(main.get_pixel(256, 256), [255, 0, 0]), "{:?}", main.get_pixel(256, 256));
        assert!(!out.main.windows(4).any(|w| w == b"Exif"));
    }

    #[test]
    fn exif_orientation_is_applied_then_stripped() {
        // Orientation 6 = xoay 90° theo chiều kim đồng hồ khi hiển thị: cột trái → hàng trên.
        let src = jpeg_with_exif(300, 200, 6);
        assert!(src.windows(3).any(|w| w == b"GPS"));
        let out = process(&src).unwrap();
        let main = decode(&out.main);
        assert_eq!(out.main_side, 200, "ảnh gốc nhỏ hơn 512 → không phóng to");
        assert!(near(main.get_pixel(100, 10), [255, 0, 0]), "trên phải đỏ: {:?}", main.get_pixel(100, 10));
        assert!(near(main.get_pixel(100, 190), [0, 0, 255]), "dưới phải xanh: {:?}", main.get_pixel(100, 190));
        for jpeg in [&out.main, &out.thumb] {
            assert!(!jpeg.windows(4).any(|w| w == b"Exif") && !jpeg.windows(3).any(|w| w == b"GPS"));
        }
    }

    #[test]
    fn accepts_webp() {
        let img = RgbaImage::from_pixel(256, 256, Rgba([0, 128, 0, 255]));
        let mut webp = Vec::new();
        WebPEncoder::new_lossless(&mut webp)
            .write_image(&img, 256, 256, image::ExtendedColorType::Rgba8)
            .unwrap();
        let out = process(&webp).unwrap();
        assert_eq!(decode(&out.thumb).dimensions(), (128, 128));
    }

    #[test]
    fn rejects_non_images_tiny_huge_and_corrupt() {
        assert_eq!(process(b"<svg onload=alert(1)>").unwrap_err(), AvatarImageError::UnsupportedFormat);
        assert_eq!(process(b"GIF89a....").unwrap_err(), AvatarImageError::UnsupportedFormat);
        assert_eq!(process(b"").unwrap_err(), AvatarImageError::UnsupportedFormat);

        let tiny = png(&RgbaImage::from_pixel(32, 400, Rgba([0, 0, 0, 255])));
        assert_eq!(process(&tiny).unwrap_err(), AvatarImageError::TooSmall);

        // File nhỏ nhưng khai báo quá rộng → bị Limits chặn trước khi cấp phát.
        let wide = png(&RgbaImage::from_pixel(9000, 2, Rgba([0, 0, 0, 255])));
        assert_eq!(process(&wide).unwrap_err(), AvatarImageError::TooLarge);

        let mut broken = png(&RgbaImage::from_pixel(200, 200, Rgba([0, 0, 0, 255])));
        broken.truncate(60);
        assert_eq!(process(&broken).unwrap_err(), AvatarImageError::Corrupt);
    }
}
