//! Ground-truth CSV loading and photo-type taxonomy.

use std::path::Path;

use core_matcher::normalizer::canonical_salt;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PhotoType {
    /// A clean, fully readable photo of the strip front.
    CleanFull,
    /// A torn/scissor-cut strip, often photographed front and back.
    TornCut,
    /// Poor indoor light: dim, low contrast, still recoverable.
    PoorLight,
    /// Aluminium foil with specular glare washing out the print.
    GlareFoil,
    /// Deliberately hopeless: blank, extreme blur, no readable text. The only
    /// correct answer is an abstention.
    UnreadableNegative,
}

impl PhotoType {
    /// Stable order used in the summary table.
    pub const ALL: [PhotoType; 5] = [
        PhotoType::CleanFull,
        PhotoType::TornCut,
        PhotoType::PoorLight,
        PhotoType::GlareFoil,
        PhotoType::UnreadableNegative,
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "clean_full" | "full" | "foil_back" => Some(PhotoType::CleanFull),
            "torn_cut" | "cut_strip" => Some(PhotoType::TornCut),
            "poor_light" | "dim_light" => Some(PhotoType::PoorLight),
            "glare_foil" | "glare" => Some(PhotoType::GlareFoil),
            "unreadable_negative" | "unreadable" => Some(PhotoType::UnreadableNegative),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PhotoType::CleanFull => "clean_full",
            PhotoType::TornCut => "torn_cut",
            PhotoType::PoorLight => "poor_light",
            PhotoType::GlareFoil => "glare_foil",
            PhotoType::UnreadableNegative => "unreadable_negative",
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
    /// One filename, or `front.jpg;back.jpg` for a multi-photo torn strip.
    pub filenames: Vec<String>,
    pub expected_brand: String,
    /// Canonicalised from the CSV column, so "Telmisartan 40mg" and
    /// "telmisartan 40 mg" compare equal to a predicted salt key.
    pub expected_salt_key: String,
    pub expected_release_type: String,
    pub photo_type: PhotoType,
}

impl GroundTruth {
    /// Value shown in reports (the raw CSV `filename` cell).
    pub fn filename(&self) -> String {
        self.filenames.join(";")
    }

    /// True when the row expects a medicine (all but `unreadable_negative`).
    pub fn is_readable(&self) -> bool {
        !self.expected_salt_key.is_empty()
    }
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
                "{} line {line}: unknown photo_type '{}' (expected clean_full | torn_cut | \
                 poor_light | glare_foil | unreadable_negative)",
                path.display(),
                record.photo_type
            )
        })?;
        let filenames: Vec<String> = record
            .filename
            .split(';')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        if filenames.is_empty() {
            return Err(format!(
                "{} line {line}: no photo filename in '{}'",
                path.display(),
                record.filename
            ));
        }
        rows.push(GroundTruth {
            filenames,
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
        assert!(rows.len() >= 14, "expected at least 14 rows, got {}", rows.len());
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
    fn multi_photo_rows_split_on_semicolons() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/eval_ground_truth.example.csv");
        let rows = load(&path).unwrap();
        let torn = rows
            .iter()
            .find(|row| row.filenames.len() == 2)
            .expect("a torn front+back row");
        assert_eq!(torn.photo_type, PhotoType::TornCut);
        assert!(torn.filename().contains(';'));
    }

    #[test]
    fn unreadable_negative_is_not_readable() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/eval_ground_truth.example.csv");
        let rows = load(&path).unwrap();
        let negative = rows
            .iter()
            .find(|row| row.photo_type == PhotoType::UnreadableNegative)
            .expect("an unreadable_negative row");
        assert!(!negative.is_readable());
        assert!(negative.expected_salt_key.is_empty());
    }

    #[test]
    fn unknown_photo_type_is_rejected() {
        assert!(PhotoType::parse("macro").is_none());
        assert_eq!(PhotoType::parse("FOIL_BACK"), Some(PhotoType::CleanFull));
        assert_eq!(PhotoType::parse("glare_foil"), Some(PhotoType::GlareFoil));
    }
}
