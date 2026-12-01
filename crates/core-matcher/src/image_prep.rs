//! Camera photo -> compact JPEG + base64 ready for a Gemini vision request.

use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::{load_from_memory, DynamicImage};

pub const MAX_EDGE: u32 = 1400;
const JPEG_QUALITY: u8 = 85;

#[derive(Debug, Clone)]
pub struct PreparedImage {
    pub jpeg_bytes: Vec<u8>,
    pub base64: String,
    pub width: u32,
    pub height: u32,
}

impl PreparedImage {
    /// OpenAI-compatible `image_url` value used by OpenCode Zen.
    pub fn data_url(&self) -> String {
        format!("data:image/jpeg;base64,{}", self.base64)
    }
}

/// Decode JPEG/PNG, scale the longest edge down to `max_edge`, re-encode JPEG.
pub fn prepare(bytes: &[u8], max_edge: u32) -> crate::Result<PreparedImage> {
    let decoded: DynamicImage = load_from_memory(bytes)?;
    let resized = if decoded.width().max(decoded.height()) > max_edge {
        decoded.thumbnail(max_edge, max_edge)
    } else {
        decoded
    };
    let rgb = resized.to_rgb8();
    let (width, height) = rgb.dimensions();

    let mut jpeg_bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg_bytes, JPEG_QUALITY).encode(
        rgb.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )?;
    let base64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);

    Ok(PreparedImage {
        jpeg_bytes,
        base64,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    #[test]
    fn resizes_3000x2000_to_1400px_longest_edge() {
        let source = RgbImage::from_fn(3000, 2000, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        let mut jpeg = Vec::new();
        JpegEncoder::new(&mut jpeg)
            .encode_image(&source)
            .unwrap();

        let prepared = prepare(&jpeg, MAX_EDGE).unwrap();

        assert_eq!(prepared.width.max(prepared.height), 1400);
        assert!((prepared.width as f64 / prepared.height as f64 - 1.5).abs() < 0.02);
        assert!(prepared.data_url().starts_with("data:image/jpeg;base64,"));
        let decoded = load_from_memory(&prepared.jpeg_bytes).unwrap();
        assert_eq!(decoded.width(), prepared.width);
        assert_eq!(decoded.height(), prepared.height);
    }
}
