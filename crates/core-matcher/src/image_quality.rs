//! On-device photo inspection before any cloud vision call.
//!
//! Measures four cheap metrics on the centre strip ROI (the area the camera
//! guide box covers), rejects hopeless photos locally so no API quota is spent,
//! and lifts dim/low-contrast photos with a pure-Rust gamma + percentile stretch
//! + unsharp mask before the JPEG is encoded for the provider.

use image::{DynamicImage, Rgb, RgbImage};
use serde::{Deserialize, Serialize};

use crate::image_prep::{decode_upright, encode_image, PreparedImage, MAX_EDGE};
use crate::models::NotSureReason;
use crate::Result;

/// All thresholds live here so they can be calibrated against real phone photos
/// (and overridden by the eval harness) without touching the algorithms.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityThresholds {
    /// Hard reject when the ROI is darker than this average.
    pub dark_mean_luma: f32,
    /// Hard reject when this fraction of ROI pixels is below `dark_pixel_luma`.
    pub dark_pixel_ratio: f32,
    pub dark_pixel_luma: f32,
    /// Hard reject when this fraction of ROI pixels is blown out.
    pub glare_pixel_ratio: f32,
    pub glare_luma: f32,
    /// A single contiguous blown-out specular blob this big also rejects.
    pub glare_blob_ratio: f32,
    /// Hard reject below this Laplacian variance (3x3, 480px-wide ROI).
    pub blurry_sharpness: f32,
    /// Photos dimmer than this are enhanced instead of rejected.
    pub enhance_below_luma: f32,
    /// A percentile spread narrower than this counts as flat contrast.
    pub flat_contrast_range: f32,
    pub gamma: f32,
    pub unsharp_amount: f32,
}

impl Default for QualityThresholds {
    fn default() -> Self {
        Self {
            dark_mean_luma: 32.0,
            dark_pixel_ratio: 0.65,
            dark_pixel_luma: 35.0,
            glare_pixel_ratio: 0.22,
            glare_luma: 245.0,
            glare_blob_ratio: 0.10,
            blurry_sharpness: 45.0,
            enhance_below_luma: 85.0,
            flat_contrast_range: 60.0,
            gamma: 0.65,
            unsharp_amount: 0.35,
        }
    }
}

/// The four contract metrics (plus the specular blob size that feeds the glare
/// decision, which is kept for debugging).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ImageQualityMetrics {
    pub mean_luma: f32,
    pub dark_pixel_ratio: f32,
    pub glare_pixel_ratio: f32,
    pub sharpness_score: f32,
    #[serde(default)]
    pub glare_blob_ratio: f32,
}

/// Result of inspecting one photo.
#[derive(Debug, Clone)]
pub enum QualityDecision {
    /// Good enough as-is; already re-encoded as JPEG.
    Accept {
        prepared: PreparedImage,
        metrics: ImageQualityMetrics,
    },
    /// Recovered dim/low-contrast photo, enhanced before upload.
    Enhanced {
        prepared: PreparedImage,
        metrics: ImageQualityMetrics,
    },
    /// Hopeless photo: answer locally, never call the provider.
    Rejected {
        metrics: ImageQualityMetrics,
        reason: NotSureReason,
    },
}

impl QualityDecision {
    pub fn metrics(&self) -> &ImageQualityMetrics {
        match self {
            QualityDecision::Accept { metrics, .. }
            | QualityDecision::Enhanced { metrics, .. }
            | QualityDecision::Rejected { metrics, .. } => metrics,
        }
    }

    pub fn prepared(&self) -> Option<&PreparedImage> {
        match self {
            QualityDecision::Accept { prepared, .. } | QualityDecision::Enhanced { prepared, .. } => {
                Some(prepared)
            }
            QualityDecision::Rejected { .. } => None,
        }
    }

    pub fn was_enhanced(&self) -> bool {
        matches!(self, QualityDecision::Enhanced { .. })
    }

    pub fn rejection(&self) -> Option<&NotSureReason> {
        match self {
            QualityDecision::Rejected { reason, .. } => Some(reason),
            _ => None,
        }
    }
}

fn luma_of(pixel: &Rgb<u8>) -> f32 {
    // Rec. 601 weights, kept in integer-friendly form.
    0.299 * pixel[0] as f32 + 0.587 * pixel[1] as f32 + 0.114 * pixel[2] as f32
}

/// Centre ROI matching the camera guide box: inner 70% width x 50% height.
fn roi(width: u32, height: u32) -> (u32, u32, u32, u32) {
    let roi_w = ((width as f32) * 0.70).round().max(1.0) as u32;
    let roi_h = ((height as f32) * 0.50).round().max(1.0) as u32;
    let x0 = (width.saturating_sub(roi_w)) / 2;
    let y0 = (height.saturating_sub(roi_h)) / 2;
    (x0, y0, (x0 + roi_w).min(width), (y0 + roi_h).min(height))
}

/// Variance of a 3x3 discrete Laplacian on the ROI, downscaled to 480 px wide.
fn sharpness(gray: &[f32], width: usize, height: usize) -> f32 {
    if width < 3 || height < 3 {
        return 0.0;
    }
    let mut responses = Vec::with_capacity((width - 2) * (height - 2));
    let mut sum = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let center = gray[y * width + x];
            let laplacian = gray[(y - 1) * width + x]
                + gray[(y + 1) * width + x]
                + gray[y * width + x - 1]
                + gray[y * width + x + 1]
                - 4.0 * center;
            responses.push(laplacian);
            sum += laplacian as f64;
            sum_sq += (laplacian * laplacian) as f64;
        }
    }
    let count = responses.len() as f64;
    if count == 0.0 {
        return 0.0;
    }
    let mean = sum / count;
    ((sum_sq / count) - mean * mean).max(0.0) as f32
}

/// Largest 4-connected component of blown-out pixels, as a fraction of the ROI.
fn largest_glare_blob(blown: &[bool], width: usize, height: usize) -> f32 {
    let mut seen = vec![false; blown.len()];
    let mut largest = 0usize;
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..blown.len() {
        if !blown[start] || seen[start] {
            continue;
        }
        let mut size = 0usize;
        stack.push(start);
        seen[start] = true;
        while let Some(index) = stack.pop() {
            size += 1;
            let x = index % width;
            let y = index / width;
            let mut push = |next: usize, stack: &mut Vec<usize>| {
                if !seen[next] && blown[next] {
                    seen[next] = true;
                    stack.push(next);
                }
            };
            if x > 0 {
                push(index - 1, &mut stack);
            }
            if x + 1 < width {
                push(index + 1, &mut stack);
            }
            if y > 0 {
                push(index - width, &mut stack);
            }
            if y + 1 < height {
                push(index + width, &mut stack);
            }
        }
        largest = largest.max(size);
    }
    if blown.is_empty() {
        0.0
    } else {
        largest as f32 / blown.len() as f32
    }
}

fn measure_roi(rgb: &RgbImage, thresholds: &QualityThresholds) -> ImageQualityMetrics {
    let (x0, y0, x1, y1) = roi(rgb.width(), rgb.height());
    let (roi_w, roi_h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    if roi_w == 0 || roi_h == 0 {
        return ImageQualityMetrics {
            mean_luma: 0.0,
            dark_pixel_ratio: 1.0,
            glare_pixel_ratio: 0.0,
            sharpness_score: 0.0,
            glare_blob_ratio: 0.0,
        };
    }

    let mut gray = vec![0.0_f32; roi_w * roi_h];
    let mut blown = vec![false; roi_w * roi_h];
    let mut total = 0.0_f64;
    let mut dark = 0usize;
    let mut glare = 0usize;
    for y in 0..roi_h {
        for x in 0..roi_w {
            let pixel = rgb.get_pixel(x0 + x as u32, y0 + y as u32);
            let luma = luma_of(pixel);
            let index = y * roi_w + x;
            gray[index] = luma;
            total += luma as f64;
            if luma < thresholds.dark_pixel_luma {
                dark += 1;
            }
            if luma > thresholds.glare_luma {
                glare += 1;
                blown[index] = true;
            }
        }
    }
    let count = (roi_w * roi_h) as f32;

    // Sharpness is measured on a 480px-wide copy so the score is cheap and
    // comparable across phone cameras.
    let scale = (480.0 / roi_w as f32).min(1.0);
    let small_w = ((roi_w as f32 * scale).round() as usize).max(3);
    let small_h = ((roi_h as f32 * scale).round() as usize).max(3);
    let mut small = vec![0.0_f32; small_w * small_h];
    for y in 0..small_h {
        let source_y = (y as f32 / scale as f32).min((roi_h - 1) as f32) as usize;
        for x in 0..small_w {
            let source_x = (x as f32 / scale as f32).min((roi_w - 1) as f32) as usize;
            small[y * small_w + x] = gray[source_y * roi_w + source_x];
        }
    }

    ImageQualityMetrics {
        mean_luma: (total / count as f64) as f32,
        dark_pixel_ratio: dark as f32 / count,
        glare_pixel_ratio: glare as f32 / count,
        sharpness_score: sharpness(&small, small_w, small_h),
        glare_blob_ratio: largest_glare_blob(&blown, roi_w, roi_h),
    }
}

/// 2nd/98th percentile luma, used both for flatness detection and stretching.
fn percentiles(rgb: &RgbImage) -> (u8, u8) {
    let mut histogram = [0usize; 256];
    for pixel in rgb.pixels() {
        histogram[luma_of(pixel).round().clamp(0.0, 255.0) as usize] += 1;
    }
    let total: usize = histogram.iter().sum();
    if total == 0 {
        return (0, 255);
    }
    let low_target = (total as f64 * 0.02).ceil() as usize;
    let high_target = (total as f64 * 0.98).ceil() as usize;
    let mut seen = 0usize;
    let mut low = 0u8;
    let mut high = 255u8;
    for (value, count) in histogram.iter().enumerate() {
        seen += count;
        if low == 0 && seen >= low_target.max(1) {
            low = value as u8;
        }
        if seen >= high_target {
            high = value as u8;
            break;
        }
    }
    (low, high.min(254))
}

/// Gamma lift, then a 2nd-98th percentile stretch, then a mild unsharp mask.
fn enhance(rgb: &RgbImage, thresholds: &QualityThresholds) -> RgbImage {
    let gamma = thresholds.gamma.clamp(0.1, 2.0);
    let mut lifted = RgbImage::new(rgb.width(), rgb.height());
    let mut lut = [0u8; 256];
    for (value, slot) in lut.iter_mut().enumerate() {
        let normalized = value as f32 / 255.0;
        *slot = (255.0 * normalized.powf(gamma)).round().clamp(0.0, 255.0) as u8;
    }
    for (x, y, pixel) in rgb.enumerate_pixels() {
        lifted.put_pixel(
            x,
            y,
            Rgb([lut[pixel[0] as usize], lut[pixel[1] as usize], lut[pixel[2] as usize]]),
        );
    }

    let (low, high) = percentiles(&lifted);
    let spread = high as f32 - low as f32;
    let stretched = if spread >= 8.0 {
        let scale = 255.0 / spread;
        let mut out = RgbImage::new(lifted.width(), lifted.height());
        for (x, y, pixel) in lifted.enumerate_pixels() {
            let map = |channel: u8| {
                (((channel as f32 - low as f32) * scale).clamp(0.0, 255.0)).round() as u8
            };
            out.put_pixel(x, y, Rgb([map(pixel[0]), map(pixel[1]), map(pixel[2])]));
        }
        out
    } else {
        lifted
    };

    // Mild 3x3 box blur, then v + amount * (v - blur).
    let (width, height) = stretched.dimensions();
    let source = stretched.clone();
    let amount = thresholds.unsharp_amount.clamp(0.0, 1.5);
    let mut out = RgbImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let mut sums = [0.0_f32; 3];
            let mut taps = 0.0_f32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let sx = (x as i32 + dx).clamp(0, width as i32 - 1) as u32;
                    let sy = (y as i32 + dy).clamp(0, height as i32 - 1) as u32;
                    let pixel = source.get_pixel(sx, sy);
                    for channel in 0..3 {
                        sums[channel] += pixel[channel] as f32;
                    }
                    taps += 1.0;
                }
            }
            let original = source.get_pixel(x, y);
            let mut sharpened = [0u8; 3];
            for channel in 0..3 {
                let blur = sums[channel] / taps;
                let value = original[channel] as f32 + amount * (original[channel] as f32 - blur);
                sharpened[channel] = value.round().clamp(0.0, 255.0) as u8;
            }
            out.put_pixel(x, y, Rgb(sharpened));
        }
    }
    out
}

fn upright_resized(input: &[u8], max_edge: u32) -> Result<DynamicImage> {
    let decoded = decode_upright(input)?;
    Ok(if decoded.width().max(decoded.height()) > max_edge {
        decoded.thumbnail(max_edge, max_edge)
    } else {
        decoded
    })
}

fn decide(
    metrics: ImageQualityMetrics,
    thresholds: &QualityThresholds,
) -> Option<NotSureReason> {
    if metrics.mean_luma < thresholds.dark_mean_luma
        || metrics.dark_pixel_ratio > thresholds.dark_pixel_ratio
    {
        return Some(NotSureReason::TooDark);
    }
    if metrics.glare_pixel_ratio > thresholds.glare_pixel_ratio
        || metrics.glare_blob_ratio > thresholds.glare_blob_ratio
    {
        return Some(NotSureReason::HeavyGlare);
    }
    if metrics.sharpness_score < thresholds.blurry_sharpness {
        return Some(NotSureReason::BlurryOrTooFar);
    }
    None
}

/// Inspect + (when needed) enhance one photo. Never touches the network.
pub fn assess(input: &[u8], thresholds: &QualityThresholds) -> Result<QualityDecision> {
    let image = upright_resized(input, MAX_EDGE)?;
    assess_decoded(image, thresholds)
}

/// Same gate for an already-decoded image (used by tests).
pub fn assess_decoded(image: DynamicImage, thresholds: &QualityThresholds) -> Result<QualityDecision> {
    let rgb = image.to_rgb8();
    let metrics = measure_roi(&rgb, thresholds);

    if let Some(reason) = decide(metrics, thresholds) {
        return Ok(QualityDecision::Rejected { metrics, reason });
    }
    // Flatness is measured on the whole (resized) frame, not just the ROI.
    let (low, high) = percentiles(&rgb);
    let flat = (high as f32 - low as f32) < thresholds.flat_contrast_range;
    if metrics.mean_luma < thresholds.enhance_below_luma || flat {
        let lifted = enhance(&rgb, thresholds);
        let prepared = encode_image(lifted, MAX_EDGE)?;
        return Ok(QualityDecision::Enhanced { prepared, metrics });
    }
    let prepared = encode_image(rgb, MAX_EDGE)?;
    Ok(QualityDecision::Accept { prepared, metrics })
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    fn jpeg(image: &RgbImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95)
            .encode_image(image)
            .unwrap();
        bytes
    }

    fn uniform(luma: u8, width: u32, height: u32) -> RgbImage {
        RgbImage::from_pixel(width, height, Rgb([luma, luma, luma]))
    }

    fn checkerboard(low: u8, high: u8, cell: u32, width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            let dark = ((x / cell) + (y / cell)) % 2 == 0;
            let value = if dark { low } else { high };
            Rgb([value, value, value])
        })
    }

    /// Deterministic dim texture: noise keeps sharpness high, mean stays ~55.
    fn dim_texture() -> RgbImage {
        let mut seed = 0x1234_5678u32;
        RgbImage::from_fn(640, 480, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let value = 45 + ((seed >> 16) % 21) as u8;
            Rgb([value, value, value])
        })
    }

    #[test]
    fn test_quality_gate_rejects_dark_glary_and_blurry() {
        let thresholds = QualityThresholds::default();

        let dark = assess(&jpeg(&uniform(8, 640, 480)), &thresholds).unwrap();
        assert!(
            matches!(dark.rejection(), Some(NotSureReason::TooDark)),
            "dark photo should be rejected: {:?}",
            dark.metrics()
        );
        assert!(dark.prepared().is_none(), "a rejected photo is never uploaded");

        let glare = assess(&jpeg(&uniform(252, 640, 480)), &thresholds).unwrap();
        assert!(
            matches!(glare.rejection(), Some(NotSureReason::HeavyGlare)),
            "blown-out photo should be rejected: {:?}",
            glare.metrics()
        );

        let flat = assess(&jpeg(&uniform(128, 640, 480)), &thresholds).unwrap();
        assert!(
            matches!(flat.rejection(), Some(NotSureReason::BlurryOrTooFar)),
            "flat photo should be rejected as blurry: {:?}",
            flat.metrics()
        );

        let crisp = assess(&jpeg(&checkerboard(20, 230, 8, 640, 480)), &thresholds).unwrap();
        assert!(
            matches!(crisp, QualityDecision::Accept { .. }),
            "crisp high-contrast pattern should pass: {:?}",
            crisp.metrics()
        );
        assert!(crisp.metrics().sharpness_score > thresholds.blurry_sharpness);
    }

    #[test]
    fn test_dim_photo_auto_enhancement_lifts_luma() {
        let thresholds = QualityThresholds::default();
        let source = dim_texture();
        let before = measure_roi(&source, &thresholds);
        assert!(before.mean_luma < thresholds.enhance_below_luma);

        let decision = assess(&jpeg(&source), &thresholds).unwrap();
        match &decision {
            QualityDecision::Enhanced { .. } => {}
            other => panic!("dim photo should be enhanced, got {:?}", other.metrics()),
        }
        assert!(decision.was_enhanced());

        let prepared = decision.prepared().unwrap();
        let lifted = image::load_from_memory(&prepared.jpeg_bytes).unwrap().to_rgb8();
        let after = measure_roi(&lifted, &thresholds);
        assert!(
            after.mean_luma > before.mean_luma + 10.0,
            "gamma lift should brighten the photo: {} -> {}",
            before.mean_luma,
            after.mean_luma
        );
    }

    #[test]
    fn metrics_are_finite_on_a_tiny_roi() {
        let thresholds = QualityThresholds::default();
        let metrics = measure_roi(&uniform(100, 3, 3), &thresholds);
        assert!(metrics.mean_luma.is_finite());
        assert!(metrics.sharpness_score.is_finite());
    }
}
