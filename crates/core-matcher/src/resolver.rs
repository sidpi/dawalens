//! Deterministic resolver: SQLite FTS5 candidate lookup, weighted scoring,
//! and the LASA (look-alike / sound-alike) safety gate.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::models::{GenericMatch, Medicine, ResolutionStatus, ScanResult, StripExtraction};
use crate::normalizer::{
    canonical_salt, compact_brand, join_key, normalize_brand, release_marker, release_type,
};
use crate::Result;

/// Schema shared by db-builder and the resolver. FTS rowids equal brands.id.
///
/// The FTS index is external-content so the brand and salt text is not stored
/// twice in the 253k-row database. `trigram` is deliberate: it matches any
/// substring of 3+ chars (`comet` finds `glycomet`, `lma` finds `telma`), which
/// `unicode61` cannot do and the LASA/cut-strip tests depend on. `detail` must
/// stay at its default: the trigram tokenizer rewrites any 4+ char query token
/// into an internal phrase, and `detail='none'` rejects those outright.
pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DROP TABLE IF EXISTS brands_fts;
         DROP INDEX IF EXISTS idx_brands_salt;
         DROP INDEX IF EXISTS idx_generics_salt;
         CREATE TABLE IF NOT EXISTS brands (
            id INTEGER PRIMARY KEY,
            brand_name TEXT NOT NULL,
            brand_name_norm TEXT NOT NULL,
            manufacturer TEXT,
            price_inr REAL,
            pack_size TEXT,
            canonical_salt_key TEXT NOT NULL,
            raw_composition TEXT,
            release_type TEXT NOT NULL,
            dosage_form TEXT,
            therapeutic_class TEXT,
            plain_category TEXT,
            common_use_en TEXT,
            drug_category TEXT,
            is_discontinued INTEGER NOT NULL DEFAULT 0
         );
         CREATE VIRTUAL TABLE brands_fts USING fts5(brand_name_norm, canonical_salt_key,
             content='brands', content_rowid='id', tokenize='trigram');
         CREATE TABLE IF NOT EXISTS janaushadhi_generics (
            drug_code TEXT PRIMARY KEY,
            generic_name TEXT,
            canonical_salt_key TEXT NOT NULL,
            release_type TEXT NOT NULL,
            dosage_form TEXT,
            unit_size TEXT,
            mrp_inr REAL
         );
         CREATE INDEX IF NOT EXISTS idx_brands_name_norm ON brands(brand_name_norm);
         CREATE INDEX IF NOT EXISTS idx_brands_salt_release ON brands(canonical_salt_key, release_type);
         CREATE INDEX IF NOT EXISTS idx_generics_salt_release
             ON janaushadhi_generics(canonical_salt_key, release_type);",
    )?;
    Ok(())
}

fn row_to_medicine(row: &Row<'_>) -> rusqlite::Result<Medicine> {
    Ok(Medicine {
        id: row.get(0)?,
        brand_name: row.get(1)?,
        manufacturer: row.get(2)?,
        // Stored NULL when the source has no parseable MRP.
        price_inr: row.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
        pack_size: row.get(4)?,
        canonical_salt_key: row.get(5)?,
        raw_composition: row.get(6)?,
        release_type: row.get(7)?,
        dosage_form: row.get(8)?,
        therapeutic_class: row.get(9)?,
        plain_category: row.get(10)?,
        common_use_en: row.get(11)?,
        score: 0.0,
    })
}

fn generic_for(conn: &Connection, salt_key: &str, release: &str) -> Result<Option<GenericMatch>> {
    let mut stmt = conn.prepare(
        "SELECT drug_code, generic_name, canonical_salt_key, release_type, unit_size, mrp_inr
         FROM janaushadhi_generics
         WHERE canonical_salt_key = ?1 AND release_type = ?2
         ORDER BY mrp_inr LIMIT 1",
    )?;
    let found = stmt
        .query_row(params![salt_key, release.to_uppercase()], |row| {
            Ok(GenericMatch {
                drug_code: row.get(0)?,
                generic_name: row.get(1)?,
                canonical_salt_key: row.get(2)?,
                release_type: row.get(3)?,
                unit_size: row.get(4)?,
                mrp_inr: row.get(5)?,
                score: 1.0,
            })
        })
        .optional()?;
    Ok(found)
}

/// Upper bound on the candidate pool handed to the Rust scorer. At 253k rows
/// the shortlist must stay tiny so resolution fits in a phone frame budget.
const STAGE_CAP: usize = 150;

/// Words that match most of a 253k-row table and only blur the shortlist.
const RECALL_STOPWORDS: &[&str] = &[
    "tablet", "tablets", "capsule", "capsules", "syrup", "syrups", "injection", "injections",
    "drop", "drops", "suspension", "solution", "cream", "gel", "ointment", "lotion", "powder",
    "sachet", "spray", "strip", "strips", "bottle", "pack", "tube", "oral", "mg", "ml",
];

/// Run one recall query and append unseen ids, preserving query order.
fn push_ids(
    conn: &Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
    seen: &mut HashSet<i64>,
    ranked: &mut Vec<i64>,
) {
    if let Ok(mut stmt) = conn.prepare(sql) {
        if let Ok(rows) = stmt.query_map(params, |row| row.get::<_, i64>(0)) {
            for id in rows.flatten() {
                if seen.insert(id) {
                    ranked.push(id);
                }
            }
        }
    }
}

/// SQLite-only candidate recall. Trigram FTS matches substrings of 3+ chars
/// anywhere in the brand or composition ("comet" finds "glycomet"). Sparse
/// hits fall back to a bounded LIKE on 3+ char tokens plus the salt key.
/// 1-2 char tokens (H, GP, 40) never drive recall - they only disambiguate
/// candidates already recalled. The pool is capped before fuzzy scoring.
pub fn candidate_ids(conn: &Connection, brand: &str, composition: &str) -> Vec<i64> {
    let mut tokens: Vec<String> = Vec::new();
    for token in normalize_brand(brand)
        .split_whitespace()
        .chain(normalize_brand(composition).split_whitespace())
    {
        if !tokens.iter().any(|t| t == token) {
            tokens.push(token.to_string());
        }
    }

    let salt_key = canonical_salt(composition);
    let release = release_type(&format!("{brand} {composition}"));
    let brand_norm = normalize_brand(brand);
    let comp_norm = normalize_brand(composition);
    let mut ranked: Vec<i64> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();

    // Precision first: exact brand text, an index range scan for prefixes, then
    // the exact salt+release join that cut strips and back-side-only photos
    // rely on. These are index lookups, so broad recall must never push them
    // out of the capped pool.
    if !brand_norm.is_empty() {
        push_ids(
            conn,
            "SELECT id FROM brands WHERE brand_name_norm = ?1 LIMIT 20",
            params![brand_norm],
            &mut seen,
            &mut ranked,
        );
        let prefix_end = format!("{}\u{10ffff}", brand_norm);
        push_ids(
            conn,
            "SELECT id FROM brands WHERE brand_name_norm >= ?1 AND brand_name_norm < ?2 \
             ORDER BY length(brand_name_norm) LIMIT 40",
            params![brand_norm, prefix_end],
            &mut seen,
            &mut ranked,
        );
    }
    if !salt_key.is_empty() {
        push_ids(
            conn,
            "SELECT id FROM brands WHERE canonical_salt_key = ?1 AND release_type = ?2 LIMIT 40",
            params![salt_key, release.to_uppercase()],
            &mut seen,
            &mut ranked,
        );
    }

    // Then trigram breadth for cut strips and typos: one cheap query per
    // selective token, brand tokens first. Ordering by bm25 over an OR of
    // composition words costs 30-100 ms at 253k rows, while an unordered
    // per-token probe costs under 1 ms and the Rust scorer ranks the merged
    // shortlist anyway. Form words ("tablet", "syrup") are dropped: they match
    // most of the table and only add noise to the pool.
    let mut recall_tokens: Vec<String> = Vec::new();
    let brand_tokens: Vec<&str> = brand_norm
        .split_whitespace()
        .filter(|t| t.chars().count() >= 3 && !RECALL_STOPWORDS.contains(t))
        .collect();
    recall_tokens.extend(brand_tokens.iter().map(|t| (*t).to_string()));
    if recall_tokens.len() < 2 {
        // Composition only helps when the brand text is cut or unreadable.
        for token in comp_norm
            .split_whitespace()
            .filter(|t| t.chars().count() >= 3 && !RECALL_STOPWORDS.contains(t))
        {
            if !recall_tokens.iter().any(|t| t == token) {
                recall_tokens.push(token.to_string());
            }
        }
    }
    for token in &recall_tokens {
        let phrase = format!("\"{}\"", token.replace('"', "\"\""));
        push_ids(
            conn,
            "SELECT rowid FROM brands_fts WHERE brands_fts MATCH ?1 LIMIT 60",
            params![phrase],
            &mut seen,
            &mut ranked,
        );
        if ranked.len() >= STAGE_CAP {
            break;
        }
    }

    // Last resort: a substring scan only when the trigram index found nothing
    // at all, so a 253k-row table is never LIKE-scanned on the hot path.
    if ranked.is_empty() {
        let mut clauses: Vec<&str> = Vec::new();
        let mut values: Vec<String> = Vec::new();
        for token in tokens.iter().filter(|t| t.chars().count() >= 3) {
            clauses.push("brand_name_norm LIKE ?");
            values.push(format!("%{}%", token));
        }
        if !salt_key.is_empty() {
            clauses.push("canonical_salt_key = ?");
            values.push(salt_key);
            clauses.push("release_type = ?");
            values.push(release.to_uppercase());
        }
        if !clauses.is_empty() {
            let sql = format!("SELECT id FROM brands WHERE {}", clauses.join(" OR "));
            if let Ok(mut stmt) = conn.prepare(&sql) {
                if let Ok(rows) = stmt.query_map(
                    rusqlite::params_from_iter(values.iter()),
                    |row| row.get::<_, i64>(0),
                ) {
                    for id in rows.flatten() {
                        if seen.insert(id) {
                            ranked.push(id);
                        }
                    }
                }
            }
        }
    }

    ranked.truncate(STAGE_CAP);
    ranked
}

fn token_set_score(a: &str, b: &str) -> f64 {
    let left: HashSet<String> = normalize_brand(a)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let right: HashSet<String> = normalize_brand(b)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let union = left.union(&right).count();
    if union == 0 {
        return 0.0;
    }
    left.intersection(&right).count() as f64 / union as f64
}

/// Exact > contained fragment > capped fuzzy. The cap keeps a real substring
/// hit ahead of a near-miss sibling such as Glycomet-GP 1 vs Glycomet-GP 2.
/// Form and release words that carry no brand identity. "Pan-D Capsule PR" and
/// a strip reading "Pan-D" must compare equal, otherwise a 253k-row table lets
/// "Panda Dsr" or "Astrapan-D" outrank the real strip.
const BRAND_STOPWORDS: &[&str] = &[
    "tablet", "tablets", "capsule", "capsules", "syrup", "syrups", "injection", "injections",
    "drop", "drops", "suspension", "solution", "cream", "gel", "ointment", "lotion", "powder",
    "sachet", "spray", "strip", "strips", "sr", "er", "xr", "cr", "xl", "pr", "mr", "dt", "md",
    "od", "tr", "la", "ir",
];

/// Brand text without dosage form or release noise, compacted.
fn brand_core(text: &str) -> String {
    let normalized = normalize_brand(text);
    let core: Vec<&str> = normalized
        .split_whitespace()
        .filter(|token| !BRAND_STOPWORDS.contains(token))
        .collect();
    if core.is_empty() {
        compact_brand(text)
    } else {
        core.join("")
    }
}

fn brand_similarity(query: &str, candidate: &str) -> f64 {
    let q = brand_core(query);
    let c = brand_core(candidate);
    if q.is_empty() || c.is_empty() {
        return 0.0;
    }
    if q == c {
        return 1.0;
    }
    // A brand that *starts* with the read text is a far better match than one
    // that merely embeds it somewhere: "Pan-D" must beat "Astrapan-D", and
    // "dolo 650" must beat "Aeldolo 650mg", at 253k rows.
    let longer = c.chars().count().max(q.chars().count()) as f64;
    let shorter = c.chars().count().min(q.chars().count()) as f64;
    let tightness = shorter / longer;
    if c.starts_with(&q) || q.starts_with(&c) {
        return 0.90 + 0.08 * tightness;
    }
    if c.contains(&q) || q.contains(&c) {
        return 0.72 + 0.18 * tightness;
    }
    (strsim::jaro_winkler(&q, &c).max(token_set_score(query, candidate)) * 0.80).min(0.80)
}

fn salt_similarity(query: &str, candidate: &str) -> f64 {
    if query.is_empty() || candidate.is_empty() {
        return 0.0;
    }
    if query == candidate {
        return 1.0;
    }
    let left: HashSet<&str> = query.split('+').collect();
    let right: HashSet<&str> = candidate.split('+').collect();
    let overlap = left.intersection(&right).count();
    if overlap == 0 {
        0.0
    } else {
        overlap as f64 / left.len().max(right.len()) as f64
    }
}

fn retake(tip: &str) -> ScanResult {
    ScanResult {
        status: ResolutionStatus::RetakeRequired {
            tip: tip.to_string(),
        },
        plain_category: None,
        purpose_en: None,
        explanation_localized: None,
        provider_used: String::new(),
        model_used: String::new(),
        fallback_attempts: 0,
    }
}

/// Resolve one photo or merged front+back photos against medicines.db.
pub fn resolve(conn: &Connection, extractions: &[StripExtraction]) -> Result<ScanResult> {
    let brand_text = extractions
        .iter()
        .filter_map(|e| e.brand_text.as_deref())
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let composition_text = extractions
        .iter()
        .filter_map(|e| e.composition_text.as_deref())
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let quality_issue = extractions
        .iter()
        .map(|e| e.quality_issue.as_str())
        .find(|q| *q != "none")
        .unwrap_or("none")
        .to_string();
    let confidence = extractions
        .iter()
        .map(|e| e.confidence)
        .fold(1.0_f64, f64::min);

    if quality_issue != "none" && confidence < 0.55 {
        return Ok(retake(
            "Photo is blurry or cut off. Hold the strip flat in good light and photograph the full name and composition.",
        ));
    }
    if brand_text.trim().is_empty() && composition_text.trim().is_empty() {
        return Ok(retake(
            "Nothing readable on this photo. Show the front for the brand or the back for the composition.",
        ));
    }

    // Short-only fragments cannot be recalled: trigram needs 3 chars and a
    // LIKE scan would flood the pool. Keep short tokens for scoring only.
    let brand_tokens: Vec<String> = normalize_brand(&brand_text)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if composition_text.trim().is_empty()
        && !brand_tokens.is_empty()
        && brand_tokens.iter().all(|t| t.chars().count() < 3)
    {
        if quality_issue != "none" {
            return Ok(retake(
                "Only a short fragment is visible and the photo is unclear. Photograph the whole strip in good light.",
            ));
        }
        return Ok(ScanResult {
            status: ResolutionStatus::FlipStripRequired {
                candidates: Vec::new(),
                prompt: format!(
                    "Only the short fragment \"{}\" is readable. Photograph the full strip name or its composition side before use.",
                    brand_text.trim()
                ),
            },
            plain_category: None,
            purpose_en: None,
            explanation_localized: None,
            provider_used: String::new(),
            model_used: String::new(),
            fallback_attempts: 0,
        });
    }

    let salt_key = canonical_salt(&composition_text);
    // The marker is often printed on the brand ("Glycomet 500 SR") while the
    // composition simply says "Metformin 500mg", so both texts are read.
    let release_text = format!("{brand_text} {composition_text}");
    let release = release_type(&release_text);
    // Whether the photo actually stated SR/PR/... or we defaulted to IR.
    let explicit_release = release_marker(&release_text).is_some();

    let ids = candidate_ids(conn, &brand_text, &composition_text);
    if ids.is_empty() {
        return Ok(retake(
            "No matching strip was found. Photograph the whole strip and its composition side.",
        ));
    }
    let mut sql = String::from(
        "SELECT id, brand_name, manufacturer, price_inr, pack_size, canonical_salt_key, \
         raw_composition, release_type, dosage_form, therapeutic_class, plain_category, common_use_en \
         FROM brands",
    );
    if !ids.is_empty() {
        let placeholders = vec!["?"; ids.len()].join(",");
        sql.push_str(&format!(" WHERE id IN ({})", placeholders));
    }
    let mut stmt = conn.prepare(&sql)?;
    let mut candidates: Vec<Medicine> = stmt
        .query_map(rusqlite::params_from_iter(ids.iter()), row_to_medicine)?
        .filter_map(|row| row.ok())
        .collect();

    for candidate in &mut candidates {
        let brand = brand_similarity(&brand_text, &candidate.brand_name);
        let salt = salt_similarity(&salt_key, &candidate.canonical_salt_key);
        // A marker the strip never printed must not veto a correct brand
        // ("Pan-D" is stocked as "Capsule PR"), but an explicit mismatch such
        // as "500 SR" vs a plain tablet still has to lose.
        let strength_release = if release == candidate.release_type {
            1.0
        } else if explicit_release {
            0.0
        } else {
            0.35
        };
        candidate.score = 0.55 * brand + 0.35 * salt + 0.10 * strength_release;
    }
    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });

    // Back-side-only fallback: no brand text, so join strictly on salt + release.
    if brand_text.trim().is_empty() {
        let key = join_key(&salt_key, &release);
        let strict: Vec<Medicine> = candidates
            .iter()
            .filter(|m| join_key(&m.canonical_salt_key, &m.release_type) == key)
            .cloned()
            .collect();
        if strict.is_empty() {
            return Ok(retake(
                "Composition was read but no matching strip was found. Photograph the other side too.",
            ));
        }
        let medicine = strict.first().cloned();
        let generic = generic_for(conn, &salt_key, &release)?;
        let (category, purpose) = category_for(conn, &salt_key, medicine.as_ref())?;
        return Ok(ScanResult {
            status: ResolutionStatus::Verified {
                medicine,
                generic_alternative: generic,
            },
            plain_category: category,
            purpose_en: purpose,
            explanation_localized: None,
            provider_used: String::new(),
            model_used: String::new(),
            fallback_attempts: 0,
        });
    }

    // Compare against the best candidate carrying a *different* salt, so two
    // pack sizes of the same medicine never hide a real LASA pair.
    let competitor = candidates.first().and_then(|top| {
        candidates
            .iter()
            .skip(1)
            .find(|candidate| candidate.canonical_salt_key != top.canonical_salt_key)
    });
    if let (Some(top), Some(runner_up)) = (candidates.first(), competitor) {
        // Relative gap: a brand-only read tops out around 0.65, so an absolute
        // 0.12 window would flag every 500/850 strength sibling.
        if (top.score - runner_up.score) / top.score.max(0.01) < 0.12 {
            return Ok(ScanResult {
                status: ResolutionStatus::FlipStripRequired {
                    candidates: vec![top.clone(), runner_up.clone()],
                    prompt: format!(
                        "This looks like {} or {}. Turn the strip over and photograph the full name before use.",
                        top.brand_name, runner_up.brand_name
                    ),
                },
                plain_category: None,
                purpose_en: None,
                explanation_localized: None,
                provider_used: String::new(),
                model_used: String::new(),
                fallback_attempts: 0,
            });
        }
    }

    let medicine = candidates.first().cloned();
    match medicine {
        Some(m) => {
            let generic = generic_for(conn, &m.canonical_salt_key, &m.release_type)?;
            Ok(ScanResult {
                status: ResolutionStatus::Verified {
                    medicine: Some(m.clone()),
                    generic_alternative: generic,
                },
                plain_category: Some(m.plain_category),
                purpose_en: Some(m.common_use_en),
                explanation_localized: None,
                provider_used: String::new(),
                model_used: String::new(),
                fallback_attempts: 0,
            })
        }
        None => Ok(retake(
            "The strip name did not match any known medicine. Photograph the whole strip.",
        )),
    }
}

/// Purpose is still needed when only the composition side was readable.
fn category_for(
    conn: &Connection,
    salt_key: &str,
    medicine: Option<&Medicine>,
) -> Result<(Option<String>, Option<String>)> {
    if let Some(m) = medicine {
        return Ok((Some(m.plain_category.clone()), Some(m.common_use_en.clone())));
    }
    let mut stmt = conn.prepare(
        "SELECT plain_category, common_use_en FROM brands WHERE canonical_salt_key = ?1 LIMIT 1",
    )?;
    Ok(stmt
        .query_row(params![salt_key], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?
        .unwrap_or((None, None)))
}
