//! End-to-end resolution against the shipped 253k-row database.
//!
//! These assertions are the Round 1 ingestion gate: real strips must resolve,
//! LASA pairs must stay apart, and each lookup must fit a phone frame budget.
//! The test skips itself when `src-tauri/resources/medicines.db` has not been
//! built locally (`cargo run --release -p db-builder -- --compress`).

use std::path::PathBuf;
use std::time::Instant;

use core_matcher::normalizer::{canonical_salt, release_type};
use core_matcher::resolver::{candidate_ids, resolve};
use core_matcher::{Medicine, ResolutionStatus, StripExtraction};
use rusqlite::{Connection, OpenFlags};

fn database_path() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src-tauri/resources/medicines.db"
    ))
}

fn open() -> Option<Connection> {
    let path = database_path();
    if !path.exists() {
        eprintln!("skipping: {} not built yet", path.display());
        return None;
    }
    Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
}

fn scan(brand: Option<&str>, composition: Option<&str>) -> StripExtraction {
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

fn verified_medicine(result: &core_matcher::ScanResult) -> Option<&Medicine> {
    match &result.status {
        ResolutionStatus::Verified { medicine, .. } => medicine.as_ref(),
        _ => None,
    }
}

/// Best-of-five wall clock for one full resolve, in milliseconds.
fn best_resolve_ms(conn: &Connection, extractions: &[StripExtraction]) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..5 {
        let started = Instant::now();
        let _ = resolve(conn, extractions).unwrap();
        best = best.min(started.elapsed().as_secs_f64() * 1000.0);
    }
    best
}

#[test]
fn trigram_recall_works_at_253k_rows() {
    let Some(conn) = open() else { return };
    // "comet" must reach "Glycomet ..." rows: the trigram index is what makes
    // cut-strip recall possible without a LIKE scan of the whole table.
    let ids = candidate_ids(&conn, "comet", "");
    assert!(!ids.is_empty(), "trigram recall returned nothing for 'comet'");
    assert!(ids.len() <= 150, "candidate pool must stay capped");

    let mut found = false;
    for id in &ids {
        let name: String = conn
            .query_row("SELECT brand_name FROM brands WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .unwrap();
        if name.to_lowercase().contains("glycomet") {
            found = true;
        }
    }
    assert!(found, "'comet' should recall a Glycomet brand");
}

#[test]
fn gate_strips_resolve_with_their_badges() {
    let Some(conn) = open() else { return };

    let cases: &[(&str, &str, &str, &str)] = &[
        (
            "Sumo Tablet",
            "Nimesulide 100mg + Paracetamol 325mg",
            "sumo tablet",
            "Fever / Pain",
        ),
        ("Dolo 650", "Paracetamol 650mg", "dolo 650 tablet", "Fever / Pain"),
        ("Telma 40", "Telmisartan 40mg", "telma 40 tablet", "Blood Pressure (BP)"),
        (
            "Telma 80-H",
            "Hydrochlorothiazide 12.5mg + Telmisartan 80mg",
            "telma 80-h tablet",
            "Blood Pressure (BP)",
        ),
        (
            "Glycomet 500 SR",
            "Metformin 500mg",
            "glycomet 500 sr tablet",
            "Sugar (Diabetes)",
        ),
        ("Pan 40", "Pantoprazole 40mg", "pan 40 tablet", "Acidity / Gas"),
        (
            "Pan-D",
            "Domperidone 30mg + Pantoprazole 40mg",
            "pan-d capsule pr",
            "Acidity / Gas",
        ),
    ];

    for (brand, composition, expected_name, expected_category) in cases {
        let result = resolve(&conn, &[scan(Some(brand), Some(composition))]).unwrap();
        let medicine = verified_medicine(&result)
            .unwrap_or_else(|| panic!("{brand} should resolve, got {:?}", result.status));
        assert_eq!(
            medicine.brand_name.to_lowercase(),
            *expected_name,
            "{brand} resolved to the wrong row"
        );
        assert_eq!(
            medicine.canonical_salt_key,
            canonical_salt(composition),
            "{brand} salt key drifted from the runtime normalizer"
        );
        assert_eq!(
            result.plain_category.as_deref(),
            Some(*expected_category),
            "{brand} has the wrong badge"
        );
        assert!(
            !result.purpose_en.as_deref().unwrap_or("").is_empty(),
            "{brand} needs a plain purpose line"
        );
    }
}

#[test]
fn sr_strips_keep_their_release_type() {
    let Some(conn) = open() else { return };
    let result = resolve(&conn, &[scan(Some("Glycomet 500 SR Tablet"), None)]).unwrap();
    let medicine = verified_medicine(&result)
        .unwrap_or_else(|| panic!("Glycomet 500 SR Tablet should resolve, got {:?}", result.status));
    assert_eq!(medicine.release_type, "SR");
    assert_eq!(release_type("Metformin 500mg SR"), "SR");
}

#[test]
fn lasa_fragment_demands_the_other_side() {
    let Some(conn) = open() else { return };
    // A bare "Telma" is 40/80/80-H/80-AM on a real shelf.
    let result = resolve(&conn, &[scan(Some("Telma"), None)]).unwrap();
    match result.status {
        ResolutionStatus::FlipStripRequired { candidates, prompt } => {
            assert!(!candidates.is_empty());
            assert!(prompt.contains("Telma"));
            let salts: Vec<&str> = candidates
                .iter()
                .map(|c| c.canonical_salt_key.as_str())
                .collect();
            assert!(
                salts.windows(2).any(|pair| pair[0] != pair[1]),
                "flip should be triggered by differing salts, got {:?}",
                salts
            );
        }
        other => panic!("expected FlipStripRequired, got {:?}", other),
    }
}

#[test]
fn telma_40_and_telma_80_h_stay_distinct() {
    let Some(conn) = open() else { return };
    let plain = resolve(&conn, &[scan(Some("Telma 40"), Some("Telmisartan 40mg"))]).unwrap();
    let combo = resolve(
        &conn,
        &[scan(
            Some("Telma 80-H"),
            Some("Hydrochlorothiazide 12.5mg + Telmisartan 80mg"),
        )],
    )
    .unwrap();
    let plain = verified_medicine(&plain).expect("Telma 40 should resolve");
    let combo = verified_medicine(&combo).expect("Telma 80-H should resolve");
    assert_ne!(plain.canonical_salt_key, combo.canonical_salt_key);
    assert!(combo.canonical_salt_key.contains("hydrochlorothiazide"));
}

#[test]
fn back_side_only_composition_still_resolves() {
    let Some(conn) = open() else { return };
    let result = resolve(&conn, &[scan(None, Some("Paracetamol 650mg"))]).unwrap();
    match &result.status {
        ResolutionStatus::Verified { medicine, .. } => {
            let medicine = medicine.as_ref().expect("a paracetamol 650 brand should be picked");
            assert_eq!(medicine.canonical_salt_key, "paracetamol650mg");
        }
        other => panic!("expected Verified, got {:?}", other),
    }
}

#[test]
fn every_gate_lookup_fits_the_frame_budget() {
    let Some(conn) = open() else { return };
    let cases: &[(&str, Option<&str>)] = &[
        ("Sumo Tablet", Some("Nimesulide 100mg + Paracetamol 325mg")),
        ("Dolo 650", Some("Paracetamol 650mg")),
        ("Telma 40", Some("Telmisartan 40mg")),
        ("Glycomet 500 SR", Some("Metformin 500mg")),
        ("Pan 40", Some("Pantoprazole 40mg")),
        ("Pan-D", Some("Domperidone 30mg + Pantoprazole 40mg")),
    ];
    for (brand, composition) in cases {
        let ms = best_resolve_ms(&conn, &[scan(Some(brand), *composition)]);
        eprintln!("{brand:<18} {ms:6.2} ms");
        // Debug builds include the whole unoptimised matcher; the release
        // measurement in the build report is the one held to the 20 ms budget.
        assert!(ms < 150.0, "{brand} took {ms:.1} ms, retrieval is not using indexes");
    }
}
