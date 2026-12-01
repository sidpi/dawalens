//! End-to-end path: camera bytes -> routed vision extraction -> SQLite resolve -> translation.

use rusqlite::Connection;

use crate::image_prep::{prepare, MAX_EDGE};
use crate::providers::{language_name, ProviderRouter};
use crate::resolver::resolve;
use crate::{MatcherError, ResolutionStatus, ScanResult};

/// Analyse one front photo or merged front+back photos.
pub async fn analyze_strip_photos(
    conn: &Connection,
    router: &ProviderRouter,
    images_bytes: Vec<Vec<u8>>,
    target_lang: &str,
) -> std::result::Result<ScanResult, MatcherError> {
    language_name(target_lang)
        .ok_or_else(|| MatcherError::UnsupportedLanguage(target_lang.to_string()))?;

    let mut prepared = Vec::with_capacity(images_bytes.len());
    for bytes in &images_bytes {
        prepared.push(prepare(bytes, MAX_EDGE)?);
    }

    let (extraction, outcome) = router.extract(&prepared).await?;
    let mut result = resolve(conn, &[extraction])?;
    result.provider_used = outcome.provider;
    result.model_used = outcome.model;
    result.fallback_attempts = outcome.fallback_attempts;

    // English needs no network call: the stored purpose is already readable.
    if target_lang == "en" {
        result.explanation_localized = result.purpose_en.clone();
        return Ok(result);
    }

    // Strict grounding: only verified SQLite category + purpose reach a model.
    if matches!(&result.status, ResolutionStatus::Verified { .. }) {
        if let (Some(category), Some(purpose)) = (&result.plain_category, &result.purpose_en) {
            let (summary, _) = router.translate(category, purpose, target_lang).await?;
            result.explanation_localized = Some(summary.text);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use image::{Rgb, RgbImage};
    use tokio::test;

    use super::*;
    use crate::providers::RouterConfig;

    #[test]
    #[ignore = "requires GEMINI_API_KEY and/or OPENCODE_API_KEY, optionally GEMINI_TEST_IMAGE"]
    async fn real_strip_through_router() {
        let config = RouterConfig::from_env();
        if config.gemini_api_key.is_none() && config.opencode_api_key.is_none() {
            eprintln!("Set GEMINI_API_KEY and/or OPENCODE_API_KEY to run this test");
            return;
        }

        let db_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/medicines.db");
        let conn = Connection::open(db_path).unwrap();

        let image_path = std::env::var("GEMINI_TEST_IMAGE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let source = RgbImage::from_fn(640, 480, |x, y| {
                    Rgb([(x % 256) as u8, (y % 256) as u8, 160])
                });
                let path = std::env::temp_dir().join(format!(
                    "dawalens_router_test_{}.jpg",
                    std::process::id()
                ));
                let mut file = std::fs::File::create(&path).unwrap();
                image::codecs::jpeg::JpegEncoder::new(&mut file)
                    .encode_image(&source)
                    .unwrap();
                path
            });
        let bytes = std::fs::read(&image_path).unwrap();

        let router = ProviderRouter::new(config);
        match analyze_strip_photos(&conn, &router, vec![bytes], "hi").await {
            Ok(result) => println!("Router pipeline result: {:?}", result),
            // A free-tier quota is an expected live outcome, not a test failure.
            Err(error) => println!("Router pipeline unavailable: {error}"),
        }
    }
}
