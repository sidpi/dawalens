//! Ground-truth CSV loading and photo-type taxonomy.

use std::path::Path;

use core_matcher::normalizer::canonical_salt;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PhotoType {
    Full,
    FoilBack,
    CutStrip,
    DimLight,
}

impl PhotoType {
    /// Stable order used in the summary table.
    pub const ALL: [PhotoType; 4] = [
        PhotoType::Full,
        PhotoType::FoilBack,
        PhotoType::CutStrip,
        PhotoType::DimLight,
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Some(PhotoType::Full),
            "foil_back" => Some(PhotoType::FoilBack),
            "cut_strip" => Some(PhotoType::CutStrip),
            "dim_light" => Some(PhotoType::DimLight),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PhotoType::Full => "full",
            PhotoType::FoilBack => "foil_back",
            PhotoType::CutStrip => "cut_strip",
            PhotoType::DimLight => "dim_light",
        }
    }
}

#[derive(Debug, Deserialize)]
struct TruthCsvRow {
    filename: String,
    expected_brand: String,
    expected_canonical_salt: String,
    expected_release_type: String,
    photo_type: String,
}

#[derive(Debug, Clone)]
pub struct GroundTruth {
    pub filename: String,
    pub expected_brand: String,
    /// Canonicalised from the CSV column, so "Telmisartan 40mg" and
    /// "telmisartan 40 mg" compare equal to a predicted salt key.
    pub expected_salt_key: String,
    pub expected_release_type: String,
    pub photo_type: PhotoType,
}

pub fn load(path: &Path) -> Result<Vec<GroundTruth>, String> {
    let mut reader = csv::Reader::from_path(path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;

    let mut rows = Vec::new();
    for (index, record) in reader.deserialize::<TruthCsvRow>().enumerate() {
        let line = index + 2; // header is line 1
        let record =
            record.map_err(|error| format!("{} line {line}: {error}", path.display()))?;
        if record.filename.trim().is_empty() && record.expected_brand.trim().is_empty() {
            continue;
        }
        let photo_type = PhotoType::parse(&record.photo_type).ok_or_else(|| {
            format!(
                "{} line {line}: unknown photo_type '{}' (expected full | foil_back | cut_strip | dim_light)",
                path.display(),
                record.photo_type
            )
        })?;
        rows.push(GroundTruth {
            filename: record.filename.trim().to_string(),
            expected_brand: record.expected_brand.trim().to_string(),
            expected_salt_key: canonical_salt(&record.expected_canonical_salt),
            expected_release_type: record.expected_release_type.trim().to_uppercase(),
            photo_type,
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_example_ground_truth_parses() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/eval_ground_truth.example.csv");
        let rows = load(&path).unwrap();
        assert!(rows.len() >= 12, "expected the 12-row example, got {}", rows.len());
        for photo_type in PhotoType::ALL {
            assert!(
                rows.iter().any(|row| row.photo_type == photo_type),
                "example CSV has no {} row",
                photo_type.as_str()
            );
        }
        let telma_h = rows
            .iter()
            .find(|row| row.expected_brand == "Telma-H")
            .expect("Telma-H LASA row");
        assert_eq!(telma_h.expected_release_type, "IR");
        assert!(telma_h.expected_salt_key.contains("hydrochlorothiazide"));
    }

    #[test]
    fn unknown_photo_type_is_rejected() {
        assert!(PhotoType::parse("macro").is_none());
        assert_eq!(PhotoType::parse("FOIL_BACK"), Some(PhotoType::FoilBack));
    }
}
