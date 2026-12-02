//! Camera photo -> upright JPEG + base64 ready for a vision provider.

use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{load_from_memory, DynamicImage, RgbImage};

pub const MAX_EDGE: u32 = 1600;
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

/// Accept raw bytes or a `data:image/...;base64,` URL with surrounding space.
fn decode_input(input: &[u8]) -> crate::Result<Vec<u8>> {
    let text = String::from_utf8_lossy(input);
    let trimmed = text.trim();
    let raw = if trimmed.starts_with("data:image/") {
        let (_, payload) = trimmed
            .split_once(',')
            .ok_or_else(|| crate::MatcherError::InvalidImage("malformed data URL".to_string()))?;
        base64::engine::general_purpose::STANDARD
            .decode(payload.trim())
            .map_err(|error| crate::MatcherError::InvalidImage(error.to_string()))?
    } else {
        input.to_vec()
    };
    if raw.len() < 1024 {
        return Err(crate::MatcherError::InvalidImage(format!(
            "image is only {} bytes; at least 1 KB is required",
            raw.len()
        )));
    }
    Ok(raw)
}

fn read_u16(data: &[u8], offset: usize, little_endian: bool) -> Option<u16> {
    let bytes = data.get(offset..offset + 2)?;
    Some(if little_endian {
        u16::from_le_bytes([bytes[0], bytes[1]])
    } else {
        u16::from_be_bytes([bytes[0], bytes[1]])
    })
}

fn read_u32(data: &[u8], offset: usize, little_endian: bool) -> Option<u32> {
    let bytes = data.get(offset..offset + 4)?;
    Some(if little_endian {
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    } else {
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    })
}

/// Minimal JPEG APP1/Exif reader for the orientation tag (0x0112).
fn exif_orientation(bytes: &[u8]) -> Option<u8> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut cursor = 2;
    while cursor + 4 <= bytes.len() {
        if bytes[cursor] != 0xff {
            cursor += 1;
            continue;
        }
        let marker = bytes[cursor + 1];
        if marker == 0xd8 || marker == 0xd9 || (0xd0..=0xd7).contains(&marker) {
            cursor += 2;
            continue;
        }
        let length = u16::from_be_bytes([bytes[cursor + 2], bytes[cursor + 3]]) as usize;
        if length < 2 || cursor + 2 + length > bytes.len() {
            return None;
        }
        if marker == 0xe1 {
            let payload = &bytes[cursor + 4..cursor + 2 + length];
            if payload.starts_with(b"Exif\0\0") && payload.len() >= 14 {
                let tiff = &payload[6..];
                let little_endian = match &tiff[..2] {
                    b"II" => true,
                    b"MM" => false,
                    _ => return None,
                };
                let ifd = read_u32(tiff, 4, little_endian)? as usize;
                let count = read_u16(tiff, ifd, little_endian)? as usize;
                for index in 0..count {
                    let entry = ifd + 2 + index * 12;
                    if read_u16(tiff, entry, little_endian)? != 0x0112 {
                        continue;
                    }
                    if read_u16(tiff, entry + 2, little_endian)? == 3
                        && read_u32(tiff, entry + 4, little_endian)? == 1
                    {
                        return read_u16(tiff, entry + 8, little_endian).map(|value| value as u8);
                    }
                }
            }
        }
        cursor += 2 + length;
    }
    None
}

/// Decode JPEG/PNG and rotate it upright using the EXIF orientation tag.
/// Shared with the quality gate so it inspects exactly what is uploaded.
pub fn decode_upright(input: &[u8]) -> crate::Result<DynamicImage> {
    let raw = decode_input(input)?;
    let mut decoded: DynamicImage = load_from_memory(&raw)?;
    if let Some(exif) = exif_orientation(&raw) {
        if let Some(orientation) = Orientation::from_exif(exif) {
            decoded.apply_orientation(orientation);
        }
    }
    Ok(decoded)
}

/// Scale an RGB frame to `max_edge` and encode it as the JPEG sent to providers.
pub fn encode_image(rgb: RgbImage, max_edge: u32) -> crate::Result<PreparedImage> {
    let resized = if rgb.width().max(rgb.height()) > max_edge {
        DynamicImage::ImageRgb8(rgb).thumbnail(max_edge, max_edge).to_rgb8()
    } else {
        rgb
    };
    let (width, height) = resized.dimensions();

    let mut jpeg_bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg_bytes, JPEG_QUALITY).encode(
        resized.as_raw(),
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

/// Decode JPEG/PNG, rotate EXIF upright, scale the longest edge to `max_edge`.
pub fn prepare(input: &[u8], max_edge: u32) -> crate::Result<PreparedImage> {
    let decoded = decode_upright(input)?;
    encode_image(decoded.to_rgb8(), max_edge)
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let source = RgbImage::from_fn(width, height, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes).encode_image(&source).unwrap();
        bytes
    }

    fn with_orientation(jpeg: &[u8], orientation: u8) -> Vec<u8> {
        let tiff = [
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0,
            0, 0, 0, 0,
        ];
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&tiff);
        let length = (payload.len() + 2) as u16;
        let mut out = vec![0xff, 0xd8, 0xff, 0xe1];
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(&payload);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    #[test]
    fn resizes_3000x2000_to_1600px_longest_edge() {
        let prepared = prepare(&jpeg(3000, 2000), MAX_EDGE).unwrap();
        assert_eq!(prepared.width.max(prepared.height), 1600);
        assert!((prepared.width as f64 / prepared.height as f64 - 1.5).abs() < 0.02);
    }

    #[test]
    fn test_base64_and_exif_prep() {
        let rotated = with_orientation(&jpeg(3000, 2000), 6);
        let encoded = base64::engine::general_purpose::STANDARD.encode(&rotated);
        let data_url = format!("  data:image/jpeg;base64,{encoded}  ");
        let prepared = prepare(data_url.as_bytes(), MAX_EDGE).unwrap();
        // EXIF 6 rotates 90 degrees, so the tall edge is the height.
        assert_eq!(prepared.height, 1600);
        assert!(prepared.width < prepared.height);
        assert!(prepared.data_url().starts_with("data:image/jpeg;base64,"));
    }

    #[test]
    fn rejects_tiny_images() {
        assert!(prepare(b"tiny", MAX_EDGE).is_err());
    }
}
