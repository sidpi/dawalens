//! Deterministic synthetic stress photos for threshold calibration.
//!
//! Takes clean strip photos and writes four variants next to them:
//! `__poor_light`, `__glare_foil`, `__blurry` and `__torn_cut`. No randomness:
//! the same input always produces byte-identical output.

use std::path::{Path, PathBuf};

use image::{DynamicImage, Rgb, RgbImage};

const JPEG_QUALITY: u8 = 88;

fn load_rgb(path: &Path) -> Result<RgbImage, String> {
    let image = image::open(path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    Ok(image.to_rgb8())
}

fn write_jpeg(image: &RgbImage, path: &Path) -> Result<(), String> {
    let mut file =
        std::fs::File::create(path).map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, JPEG_QUALITY)
        .encode_image(image)
        .map_err(|error| format!("cannot encode {}: {error}", path.display()))
}

/// Dim, low-contrast indoor light: gamma down plus a slight lift of black.
fn poor_light(source: &RgbImage) -> RgbImage {
    RgbImage::from_fn(source.width(), source.height(), |x, y| {
        let pixel = source.get_pixel(x, y);
        let map = |channel: u8| {
            let value = channel as f32 / 255.0;
            (255.0 * (value * 0.42 + 0.03)).round().clamp(0.0, 255.0) as u8
        };
        Rgb([map(pixel[0]), map(pixel[1]), map(pixel[2])])
    })
}

/// A smooth specular blob over the centre, like a tube light on silver foil.
fn glare_foil(source: &RgbImage) -> RgbImage {
    let (width, height) = source.dimensions();
    let center_x = width as f32 * 0.5;
    let center_y = height as f32 * 0.45;
    let radius = (width.min(height) as f32) * 0.42;
    RgbImage::from_fn(width, height, |x, y| {
        let pixel = source.get_pixel(x, y);
        let dx = x as f32 - center_x;
        let dy = y as f32 - center_y;
        let distance = (dx * dx + dy * dy).sqrt() / radius;
        let wash = (1.0 - (distance * distance).min(1.0)) * 0.95;
        let map = |channel: u8| {
            (channel as f32 * (1.0 - wash) + 255.0 * wash)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Rgb([map(pixel[0]), map(pixel[1]), map(pixel[2])])
    })
}

/// 5x5 box blur, which drops the Laplacian variance well below the gate.
fn blurry(source: &RgbImage) -> RgbImage {
    let (width, height) = source.dimensions();
    let mut out = RgbImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let mut sums = [0.0_f32; 3];
            let mut taps = 0.0_f32;
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let sx = (x as i32 + dx).clamp(0, width as i32 - 1) as u32;
                    let sy = (y as i32 + dy).clamp(0, height as i32 - 1) as u32;
                    let pixel = source.get_pixel(sx, sy);
                    for channel in 0..3 {
                        sums[channel] += pixel[channel] as f32;
                    }
                    taps += 1.0;
                }
            }
            out.put_pixel(
                x,
                y,
                Rgb([
                    (sums[0] / taps).round() as u8,
                    (sums[1] / taps).round() as u8,
                    (sums[2] / taps).round() as u8,
                ]),
            );
        }
    }
    out
}

/// Crops to the left 45% with a deterministic torn white edge.
fn torn_cut(source: &RgbImage) -> RgbImage {
    let (width, height) = source.dimensions();
    let keep = ((width as f32) * 0.45).round().max(1.0) as u32;
    RgbImage::from_fn(keep, height, |x, y| {
        let tear = (y as f32 * 0.37).sin() * 6.0;
        if (x as f32) > (keep as f32 - 6.0 + tear) {
            return Rgb([245, 243, 236]);
        }
        *source.get_pixel(x.min(width - 1), y)
    })
}

fn variant_names(stem: &str) -> [(&'static str, PathBuf); 4] {
    [
        ("__poor_light", PathBuf::from(format!("{stem}__poor_light.jpg"))),
        ("__glare_foil", PathBuf::from(format!("{stem}__glare_foil.jpg"))),
        ("__blurry", PathBuf::from(format!("{stem}__blurry.jpg"))),
        ("__torn_cut", PathBuf::from(format!("{stem}__torn_cut.jpg"))),
    ]
}

/// Writes the four variants of every photo in `input_dir` into `out_dir`.
/// Returns the written paths.
pub fn synthesize(input_dir: &Path, out_dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !input_dir.is_dir() {
        return Err(format!(
            "{} is not a directory; pass the folder of clean photos with --images",
            input_dir.display()
        ));
    }
    std::fs::create_dir_all(out_dir)
        .map_err(|error| format!("cannot create {}: {error}", out_dir.display()))?;

    let mut entries: Vec<PathBuf> = std::fs::read_dir(input_dir)
        .map_err(|error| format!("cannot read {}: {error}", input_dir.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .map(str::to_ascii_lowercase)
                .is_some_and(|extension| matches!(extension.as_str(), "jpg" | "jpeg" | "png"))
        })
        // Never re-synthesise an already-synthesised photo.
        .filter(|path| {
            !path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.contains("__"))
        })
        .collect();
    entries.sort();

    let mut written = Vec::new();
    for path in entries {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| format!("{} has no usable file name", path.display()))?;
        let source = load_rgb(&path)?;
        for (suffix, name) in variant_names(stem) {
            let image: DynamicImage = match suffix {
                "__poor_light" => DynamicImage::ImageRgb8(poor_light(&source)),
                "__glare_foil" => DynamicImage::ImageRgb8(glare_foil(&source)),
                "__blurry" => DynamicImage::ImageRgb8(blurry(&source)),
                _ => DynamicImage::ImageRgb8(torn_cut(&source)),
            };
            let destination = out_dir.join(name);
            write_jpeg(&image.to_rgb8(), &destination)?;
            written.push(destination);
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source_image() -> RgbImage {
        RgbImage::from_fn(240, 160, |x, y| {
            let value = if (x / 8 + y / 8) % 2 == 0 { 30 } else { 220 };
            Rgb([value, value, value])
        })
    }

    #[test]
    fn synthesize_writes_four_variants_for_a_clean_photo() {
        let root = std::env::temp_dir().join(format!("dawalens_stress_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let input = root.join("clean");
        let output = root.join("stress");
        std::fs::create_dir_all(&input).unwrap();
        let source = source_image();
        let mut file = std::fs::File::create(input.join("strip.jpg")).unwrap();
        image::codecs::jpeg::JpegEncoder::new(&mut file)
            .encode_image(&source)
            .unwrap();

        let written = synthesize(&input, &output).unwrap();
        assert_eq!(written.len(), 4, "one variant per stress condition");
        for path in &written {
            assert!(path.exists(), "{} missing", path.display());
        }
        let names: Vec<String> = written
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        for needle in ["__poor_light", "__glare_foil", "__blurry", "__torn_cut"] {
            assert!(
                names.iter().any(|name| name.starts_with("strip") && name.contains(needle)),
                "missing {needle} in {names:?}"
            );
        }

        // Re-running must not feed its own output back in.
        let second = synthesize(&input, &output).unwrap();
        assert_eq!(second.len(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn variants_are_deterministic_and_dimmed_or_cropped() {
        let source = source_image();
        let dim = poor_light(&source);
        let dim_again = poor_light(&source);
        assert_eq!(dim.as_raw(), dim_again.as_raw());
        assert!(dim.get_pixel(10, 10)[0] < source.get_pixel(10, 10)[0]);

        let glare = glare_foil(&source);
        assert!(glare.get_pixel(120, 72)[0] > 240, "centre must be blown out");

        let torn = torn_cut(&source);
        assert_eq!(torn.width(), (240.0 * 0.45) as u32);
        assert_eq!(torn.height(), source.height());
    }
}
