pub mod guidance;
pub mod image_prep;
pub mod image_quality;
pub mod json_guard;
pub mod models;
pub mod normalizer;
pub mod pipeline;
pub mod providers;
pub mod resolver;
pub mod submission;

pub use image_quality::{ImageQualityMetrics, QualityDecision, QualityThresholds};
pub use models::{
    GenericMatch, Medicine, NotSureInfo, NotSureReason, PhotoDiagnostics, RecommendedAction,
    ResolutionStatus, ScanDiagnostics, ScanResult, ScoreDebug, StripExtraction,
};
pub use providers::{
    LocalizedSummary, ModelTarget, ProviderError, ProviderKind, ProviderRouter, RouterConfig,
    VisionProvider,
};

#[derive(Debug, thiserror::Error)]
pub enum DawaError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("invalid image: {0}")]
    InvalidImage(String),
    #[error("vision not supported by model: {0}")]
    VisionNotSupported(String),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Gemini request failed: {0}")]
    Gemini(String),
    #[error("rate limited by provider; retry after {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },
    #[error("unsupported language: {0}")]
    UnsupportedLanguage(String),
    #[error("no vision provider configured")]
    NoProviderConfigured,
    #[error("all providers rejected credentials: {0}")]
    AuthFailed(String),
    #[error("all providers exhausted: {0}")]
    ProviderExhausted(String),
    #[error("invalid submission: {0}")]
    InvalidSubmission(String),
}

/// Public error name for the mobile-facing pipeline.
pub type MatcherError = DawaError;
pub type Result<T> = std::result::Result<T, DawaError>;

#[cfg(test)]
mod tests {
    use rusqlite::{params, Connection};

    use super::normalizer::{canonical_salt, release_type};
    use super::resolver::{candidate_ids, init_schema, resolve};
    use super::{
        NotSureReason, RecommendedAction, ResolutionStatus, StripExtraction,
    };

    fn seed_brand(
        conn: &Connection,
        id: i64,
        brand: &str,
        composition: &str,
        category: &str,
        purpose: &str,
    ) {
        let norm = super::normalizer::normalize_brand(brand);
        let core = super::normalizer::brand_core_alias(brand);
        conn.execute(
            "INSERT INTO brands (id, brand_name, brand_name_norm, brand_core_alias, manufacturer,
             price_inr, pack_size, canonical_salt_key, raw_composition, release_type, dosage_form,
             therapeutic_class, plain_category, common_use_en, source_count)
             VALUES (?1, ?2, ?3, ?4, 'Test', 10.0, '10', ?5, ?6, ?7, 'Tablet', 'Test', ?8, ?9, 4)",
            params![
                id,
                brand,
                norm,
                core,
                canonical_salt(composition),
                composition,
                release_type(composition),
                category,
                purpose
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO brands_fts (rowid, brand_name_norm, canonical_salt_key) VALUES (?1, ?2, ?3)",
            params![id, norm, canonical_salt(composition)],
        )
        .unwrap();
    }

    fn seed_generic(conn: &Connection, code: &str, name: &str, composition: &str, release: &str) {
        conn.execute(
            "INSERT INTO janaushadhi_generics (drug_code, generic_name, canonical_salt_key,
             release_type, dosage_form, unit_size, mrp_inr) VALUES (?1, ?2, ?3, ?4, 'Tablet', '10', 5.0)",
            params![code, name, canonical_salt(composition), release.to_uppercase()],
        )
        .unwrap();
    }

    fn seed_alias(conn: &Connection, alias: &str, brand_id: i64) {
        conn.execute(
            "INSERT INTO brand_aliases (alias_norm, brand_id) VALUES (?1, ?2)",
            params![alias, brand_id],
        )
        .unwrap();
    }

    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        seed_brand(&conn, 1, "Telma 40", "Telmisartan 40mg", "Blood Pressure (BP)", "High blood pressure");
        seed_brand(&conn, 2, "Telma-H", "Telmisartan 40mg + Hydrochlorothiazide 12.5mg", "Blood Pressure (BP)", "High blood pressure");
        seed_brand(&conn, 3, "Glycomet 500 SR", "Metformin HCl 500mg SR", "Sugar (Diabetes)", "Blood sugar");
        seed_brand(&conn, 4, "Glycomet-GP 1", "Metformin HCl 500mg + Glimepiride 1mg SR", "Sugar (Diabetes)", "Blood sugar");
        seed_brand(&conn, 5, "Glycomet-GP 2", "Metformin HCl 500mg + Glimepiride 2mg SR", "Sugar (Diabetes)", "Blood sugar");
        seed_brand(&conn, 6, "Calpol 500", "Paracetamol 500mg", "Fever / Pain", "Fever or body pain");
        seed_brand(&conn, 7, "Sumo", "Nimesulide 100mg + Paracetamol 325mg", "Fever / Pain", "Relieves fever and pain");
        seed_alias(&conn, "sumo", 7);
        seed_alias(&conn, "sumo tablet", 7);
        seed_brand(&conn, 8, "Sumo Cold", "Paracetamol 500mg + Phenylephrine 10mg + Chlorpheniramine 2mg", "Allergy / Cold", "Relieves cold symptoms");
        seed_alias(&conn, "sumo cold", 8);
        seed_brand(&conn, 9, "Amoxil 500", "Amoxicillin 500mg", "Antibiotic (Infection)", "Treats bacterial infection");
        seed_alias(&conn, "amoxil", 9);
        seed_brand(&conn, 10, "Dolo 650", "Paracetamol 650mg", "Fever / Pain", "Reduces fever");
        seed_brand(&conn, 11, "Dolo 650mg", "Paracetamol 650mg", "Fever / Pain", "Reduces fever");
        conn.execute("UPDATE brands SET source_count = 1 WHERE id = 11", []).unwrap();
        seed_generic(&conn, "G001", "Metformin", "Metformin HCl 500mg", "IR");
        seed_generic(&conn, "G002", "Paracetamol", "Paracetamol 500mg", "IR");
        conn
    }

    fn extraction(brand: Option<&str>, composition: Option<&str>) -> StripExtraction {
        StripExtraction {
            brand_text: brand.map(str::to_string),
            composition_text: composition.map(str::to_string),
            quality_issue: "none".to_string(),
            confidence: 0.95,
            is_cut_or_partial: false,
            salt_text: None,
            strengths: Vec::new(),
        }
    }

    fn extraction_with_salts(brand: Option<&str>, salts: &[&str]) -> StripExtraction {
        StripExtraction {
            salt_text: Some(salts.iter().map(|value| value.to_string()).collect()),
            ..extraction(brand, None)
        }
    }

    #[test]
    fn test_unlisted_sumo_never_matches_amoxil() {
        let conn = test_db();
        let result = resolve(
            &conn,
            &[extraction_with_salts(
                Some("Sumo"),
                &["Nimesulide 100mg", "Paracetamol 325mg"],
            )],
        )
        .unwrap();
        match result.status {
            ResolutionStatus::Verified { medicine, .. } => {
                assert_eq!(medicine.unwrap().brand_name, "Sumo");
            }
            other => panic!("expected Sumo, got {:?}", other),
        }
    }

    #[test]
    fn test_multi_source_consensus_breaks_tie() {
        let conn = test_db();
        let result = resolve(&conn, &[extraction(Some("Dolo 650"), None)]).unwrap();
        match result.status {
            ResolutionStatus::Verified { medicine, .. } => {
                assert_eq!(medicine.unwrap().brand_name, "Dolo 650");
            }
            other => panic!("expected consensus winner, got {:?}", other),
        }
    }

    #[test]
    fn test_short_brand_alias_matches_sumo_tablet() {
        let conn = test_db();
        let plain = resolve(&conn, &[extraction(Some("Sumo"), None)]).unwrap();
        assert!(matches!(
            plain.status,
            ResolutionStatus::Verified { medicine: Some(m), .. } if m.brand_name == "Sumo"
        ));
        let with_salts = resolve(
            &conn,
            &[extraction_with_salts(
                Some("Sumo"),
                &["Nimesulide 100mg", "Paracetamol 325mg"],
            )],
        )
        .unwrap();
        assert!(matches!(
            with_salts.status,
            ResolutionStatus::Verified { medicine: Some(m), .. } if m.brand_name == "Sumo"
        ));
    }

    #[test]
    fn salt_order_does_not_change_the_key() {
        let left = canonical_salt("Paracetamol 325mg + Ibuprofen 400mg");
        let right = canonical_salt("Ibuprofen 400mg + Paracetamol 325mg");
        assert_eq!(left, right);
        assert_eq!(left, "ibuprofen400mg+paracetamol325mg");
    }

    #[test]
    fn sr_brand_never_takes_an_ir_generic() {
        let conn = test_db();
        let result = resolve(
            &conn,
            &[extraction(
                Some("Glycomet 500 SR"),
                Some("Metformin HCl 500mg SR"),
            )],
        )
        .unwrap();
        match result.status {
            ResolutionStatus::Verified {
                medicine,
                generic_alternative,
            } => {
                assert_eq!(medicine.unwrap().brand_name, "Glycomet 500 SR");
                assert!(generic_alternative.is_none(), "SR must not join to an IR generic");
            }
            other => panic!("expected Verified, got {:?}", other),
        }
    }

    #[test]
    fn cut_fragment_resolves_to_glycomet_gp_2() {
        let conn = test_db();
        let result = resolve(&conn, &[extraction(Some("comet GP 2"), None)]).unwrap();
        match result.status {
            ResolutionStatus::Verified { medicine, .. } => {
                assert_eq!(medicine.unwrap().brand_name, "Glycomet-GP 2");
            }
            other => panic!("expected Verified, got {:?}", other),
        }
    }

    #[test]
    fn ambiguous_telma_fragment_demands_the_other_side() {
        let conn = test_db();
        let result = resolve(&conn, &[extraction(Some("Telma"), None)]).unwrap();
        match result.status {
            ResolutionStatus::FlipStripRequired { candidates, prompt } => {
                assert_eq!(candidates.len(), 2);
                assert_ne!(candidates[0].canonical_salt_key, candidates[1].canonical_salt_key);
                assert!(prompt.contains("Telma"));
            }
            other => panic!("expected FlipStripRequired, got {:?}", other),
        }
    }

    #[test]
    fn back_side_only_salt_resolves_without_a_brand() {
        let conn = test_db();
        let result = resolve(&conn, &[extraction(None, Some("Paracetamol 500mg"))]).unwrap();
        match result.status {
            ResolutionStatus::Verified {
                medicine,
                generic_alternative,
            } => {
                assert_eq!(medicine.unwrap().brand_name, "Calpol 500");
                assert_eq!(generic_alternative.unwrap().drug_code, "G002");
            }
            other => panic!("expected Verified, got {:?}", other),
        }
        assert_eq!(result.plain_category.as_deref(), Some("Fever / Pain"));
        assert_eq!(result.purpose_en.as_deref(), Some("Fever or body pain"));
    }

    #[test]
    fn trigram_sqlite_recalls_cut_fragment_comet_gp_2() {
        let conn = test_db();
        let ids = candidate_ids(&conn, "comet GP 2", "");
        assert!(
            ids.contains(&5),
            "SQLite recall should include Glycomet-GP 2, got {:?}",
            ids
        );
        let result = resolve(&conn, &[extraction(Some("comet GP 2"), None)]).unwrap();
        assert!(matches!(
            result.status,
            ResolutionStatus::Verified { medicine: Some(m), .. } if m.brand_name == "Glycomet-GP 2"
        ));
    }

    #[test]
    fn trigram_sqlite_recalls_missing_prefix_lma_h() {
        let conn = test_db();
        let ids = candidate_ids(&conn, "lma-H", "");
        assert!(
            ids.contains(&2),
            "SQLite recall should include Telma-H, got {:?}",
            ids
        );
        let result = resolve(&conn, &[extraction(Some("lma-H"), None)]).unwrap();
        assert!(matches!(
            result.status,
            ResolutionStatus::Verified { medicine: Some(m), .. } if m.brand_name == "Telma-H"
        ));
    }

    #[test]
    fn trigram_sqlite_missing_prefix_and_suffix_flips() {
        let conn = test_db();
        let ids = candidate_ids(&conn, "lma", "");
        assert!(ids.contains(&1) && ids.contains(&2), "got {:?}", ids);
        let result = resolve(&conn, &[extraction(Some("lma"), None)]).unwrap();
        match result.status {
            ResolutionStatus::FlipStripRequired { candidates, .. } => {
                let names: Vec<&str> = candidates.iter().map(|m| m.brand_name.as_str()).collect();
                assert!(names.contains(&"Telma 40") && names.contains(&"Telma-H"));
            }
            other => panic!("expected FlipStripRequired, got {:?}", other),
        }
    }

    #[test]
    fn short_only_fragment_flips_without_a_like_scan() {
        let conn = test_db();
        let result = resolve(&conn, &[extraction(Some("H"), None)]).unwrap();
        match result.status {
            ResolutionStatus::FlipStripRequired { candidates, prompt } => {
                assert!(candidates.is_empty());
                assert!(prompt.contains("short fragment"));
            }
            other => panic!("expected FlipStripRequired, got {:?}", other),
        }

        let mut poor = extraction(Some("H"), None);
        poor.quality_issue = "blur".to_string();
        assert!(matches!(
            resolve(&conn, &[poor]).unwrap().status,
            ResolutionStatus::NotSure(info) if info.reason == NotSureReason::BlurryOrTooFar
        ));
    }

    #[test]
    fn blurry_low_confidence_scan_abstains_with_coaching() {
        let conn = test_db();
        let mut scan = extraction(Some("Telma 40"), None);
        scan.quality_issue = "blur".to_string();
        scan.confidence = 0.40;
        match resolve(&conn, &[scan]).unwrap().status {
            ResolutionStatus::NotSure(info) => {
                assert_eq!(info.reason, NotSureReason::BlurryOrTooFar);
                assert_eq!(info.recommended_action, RecommendedAction::HoldSteadyRetake);
                assert!(!info.can_append_photo);
                assert!(!info.coaching_tip_en.is_empty());
            }
            other => panic!("expected NotSure, got {:?}", other),
        }
    }

    #[test]
    fn test_torn_strip_ambiguous_abstains_instead_of_guessing() {
        let conn = test_db();
        let mut torn = extraction(Some("Telma"), None);
        torn.is_cut_or_partial = true;
        torn.confidence = 0.45;
        match resolve(&conn, &[torn]).unwrap().status {
            ResolutionStatus::NotSure(info) => match info.reason {
                NotSureReason::TornStripAmbiguous { possible_variants } => {
                    assert!(possible_variants.iter().any(|name| name == "Telma 40"));
                    assert!(possible_variants.iter().any(|name| name == "Telma-H"));
                }
                other => panic!("expected TornStripAmbiguous, got {:?}", other),
            },
            other => panic!("expected NotSure, got {:?}", other),
        }

        // The printed salt side resolves it instead of guessing.
        let mut back = extraction(None, None);
        back.salt_text = Some(vec![
            "Telmisartan 40mg".to_string(),
            "Hydrochlorothiazide 12.5mg".to_string(),
        ]);
        back.confidence = 0.9;
        back.is_cut_or_partial = true;
        let resolved = resolve(&conn, &[back]).unwrap();
        assert!(resolved.identified_by_salt_only);
        match resolved.status {
            ResolutionStatus::Verified { medicine, .. } => {
                assert_eq!(medicine.unwrap().brand_name, "Telma-H");
            }
            other => panic!("expected Verified, got {:?}", other),
        }
    }

    #[test]
    fn test_conflicting_two_photos_abstain() {
        let conn = test_db();
        let mut front = extraction_with_salts(Some("Glycomet 500 SR"), &["Metformin HCl 500mg"]);
        front.confidence = 0.9;
        let mut back = extraction_with_salts(Some("Telma 40"), &["Telmisartan 40mg"]);
        back.confidence = 0.8;
        match resolve(&conn, &[front, back]).unwrap().status {
            ResolutionStatus::NotSure(info) => match info.reason {
                NotSureReason::ConflictingPhotos { summary } => {
                    assert!(summary.contains("Photo 1") && summary.contains("Photo 2"));
                }
                other => panic!("expected ConflictingPhotos, got {:?}", other),
            },
            other => panic!("expected NotSure, got {:?}", other),
        }
    }
}
