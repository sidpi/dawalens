//! Two-stage deterministic resolver: indexed shortlist, then safety-gated scoring.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::guidance::build_not_sure;
use crate::models::{
    GenericMatch, Medicine, NotSureReason, ResolutionStatus, ScanResult, ScoreDebug,
    StripExtraction,
};
use crate::normalizer::{
    brand_core_alias, canonical_salt, compact_brand, join_key, normalize_brand, release_marker,
    release_type,
};
use crate::Result;

/// Schema shared by db-builder and the resolver. FTS rowids equal brands.id.
pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DROP TABLE IF EXISTS brands_fts;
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
         CREATE TABLE IF NOT EXISTS brand_aliases (
            alias_norm TEXT NOT NULL,
            brand_id INTEGER NOT NULL REFERENCES brands(id)
         );
         CREATE TABLE IF NOT EXISTS janaushadhi_generics (
            drug_code TEXT PRIMARY KEY,
            generic_name TEXT,
            canonical_salt_key TEXT NOT NULL,
            release_type TEXT NOT NULL,
            dosage_form TEXT,
            unit_size TEXT,
            mrp_inr REAL
         );",
    )?;
    // Older seed databases predate these accuracy columns; add them in place.
    let columns: HashSet<String> = conn
        .prepare("PRAGMA table_info(brands)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .flatten()
        .collect();
    for (name, ddl) in [
        ("brand_core_alias", "ALTER TABLE brands ADD COLUMN brand_core_alias TEXT"),
        ("safety_caution", "ALTER TABLE brands ADD COLUMN safety_caution TEXT"),
        ("source_count", "ALTER TABLE brands ADD COLUMN source_count INTEGER NOT NULL DEFAULT 4"),
    ] {
        if !columns.contains(name) {
            conn.execute(ddl, [])?;
        }
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_brand_aliases_norm ON brand_aliases(alias_norm);
         CREATE INDEX IF NOT EXISTS idx_brands_name_norm ON brands(brand_name_norm);
         CREATE INDEX IF NOT EXISTS idx_brands_core_alias ON brands(brand_core_alias);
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
        brand_core_alias: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        manufacturer: row.get(3)?,
        price_inr: row.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
        pack_size: row.get(5)?,
        canonical_salt_key: row.get(6)?,
        raw_composition: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
        release_type: row.get(8)?,
        dosage_form: row.get::<_, Option<String>>(9)?.unwrap_or_default(),
        therapeutic_class: row.get::<_, Option<String>>(10)?.unwrap_or_default(),
        plain_category: row.get::<_, Option<String>>(11)?.unwrap_or_default(),
        common_use_en: row.get::<_, Option<String>>(12)?.unwrap_or_default(),
        safety_caution: row.get::<_, Option<String>>(13)?,
        source_count: row.get::<_, Option<i32>>(14)?.unwrap_or(4),
        score: 0.0,
    })
}

fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    let sql = format!("PRAGMA table_info({table})");
    conn.prepare(&sql)
        .and_then(|mut stmt| {
            stmt.query_map([], |row| row.get::<_, String>(1))
                .map(|rows| rows.flatten().any(|name| name == column))
        })
        .unwrap_or(false)
}

/// Explicit columns with fallbacks so legacy seed DBs and the enriched
/// four-source DB both resolve without a schema migration.
fn medicine_columns(conn: &Connection) -> String {
    let core = if has_column(conn, "brands", "brand_core_alias") {
        "COALESCE(brand_core_alias, brand_name_norm)"
    } else {
        "brand_name_norm"
    };
    let safety = if has_column(conn, "brands", "safety_caution") {
        "COALESCE(safety_caution, '')"
    } else {
        "''"
    };
    let source = if has_column(conn, "brands", "source_count") {
        "COALESCE(source_count, 4)"
    } else {
        "4"
    };
    format!(
        "id, brand_name, {core}, manufacturer, price_inr, pack_size, canonical_salt_key, \
         COALESCE(raw_composition, ''), release_type, COALESCE(dosage_form, ''), \
         COALESCE(therapeutic_class, ''), COALESCE(plain_category, ''), \
         COALESCE(common_use_en, ''), {safety}, {source}"
    )
}

fn generic_for(conn: &Connection, salt_key: &str, release: &str) -> Result<Option<GenericMatch>> {
    let mut stmt = conn.prepare(
        "SELECT drug_code, generic_name, canonical_salt_key, release_type, unit_size, mrp_inr
         FROM janaushadhi_generics
         WHERE canonical_salt_key = ?1 AND release_type = ?2
         ORDER BY mrp_inr LIMIT 1",
    )?;
    Ok(stmt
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
        .optional()?)
}

const STAGE_CAP: usize = 150;
const RECALL_STOPWORDS: &[&str] = &[
    "tablet", "tablets", "capsule", "capsules", "syrup", "syrups", "injection", "injections",
    "drop", "drops", "suspension", "solution", "cream", "gel", "ointment", "lotion", "powder",
    "sachet", "spray", "strip", "strips", "bottle", "pack", "tube", "oral", "mg", "ml",
];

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

/// Stage A: bounded candidate recall from exact/alias/FTS/salt indexes.
pub fn candidate_ids(conn: &Connection, brand: &str, composition: &str) -> Vec<i64> {
    let brand_norm = normalize_brand(brand);
    let core_alias = brand_core_alias(brand);
    let salt_key = canonical_salt(composition);
    let release = release_type(&format!("{brand} {composition}"));
    let mut ranked = Vec::new();
    let mut seen = HashSet::new();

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
        push_ids(
            conn,
            "SELECT brand_id FROM brand_aliases WHERE alias_norm = ?1 LIMIT 40",
            params![brand_norm],
            &mut seen,
            &mut ranked,
        );
        push_ids(
            conn,
            "SELECT brand_id FROM brand_aliases WHERE alias_norm LIKE ?1 || '%' \
             ORDER BY length(alias_norm) LIMIT 40",
            params![brand_norm],
            &mut seen,
            &mut ranked,
        );
    }
    if !core_alias.is_empty() && core_alias != brand_norm {
        push_ids(
            conn,
            "SELECT id FROM brands WHERE brand_core_alias = ?1 LIMIT 40",
            params![core_alias],
            &mut seen,
            &mut ranked,
        );
        push_ids(
            conn,
            "SELECT brand_id FROM brand_aliases WHERE alias_norm = ?1 LIMIT 40",
            params![core_alias],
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

    let mut recall_tokens: Vec<String> = Vec::new();
    for token in brand_norm
        .split_whitespace()
        .filter(|token| token.chars().count() >= 3 && !RECALL_STOPWORDS.contains(token))
    {
        recall_tokens.push(token.to_string());
    }
    if recall_tokens.len() < 2 {
        for token in normalize_brand(composition)
            .split_whitespace()
            .filter(|token| token.chars().count() >= 3 && !RECALL_STOPWORDS.contains(token))
        {
            if !recall_tokens.iter().any(|value| value == token) {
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

    if ranked.is_empty() {
        let mut clauses: Vec<&str> = Vec::new();
        let mut values: Vec<String> = Vec::new();
        for token in brand_norm
            .split_whitespace()
            .chain(normalize_brand(composition).split_whitespace())
            .filter(|token| token.chars().count() >= 3 && !RECALL_STOPWORDS.contains(token))
        {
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
    let left: HashSet<String> = normalize_brand(a).split_whitespace().map(str::to_string).collect();
    let right: HashSet<String> = normalize_brand(b).split_whitespace().map(str::to_string).collect();
    let union = left.union(&right).count();
    if union == 0 { 0.0 } else { left.intersection(&right).count() as f64 / union as f64 }
}

const BRAND_STOPWORDS: &[&str] = &[
    "tablet", "tablets", "capsule", "capsules", "syrup", "syrups", "injection", "injections",
    "drop", "drops", "suspension", "solution", "cream", "gel", "ointment", "lotion", "powder",
    "sachet", "spray", "strip", "strips", "sr", "er", "xr", "cr", "xl", "pr", "mr", "dt", "md",
    "od", "tr", "la", "ir",
];

fn brand_core(text: &str) -> String {
    let normalized = normalize_brand(text);
    let core: Vec<&str> = normalized
        .split_whitespace()
        .filter(|token| !BRAND_STOPWORDS.contains(token))
        .collect();
    if core.is_empty() { compact_brand(text) } else { core.join("") }
}

fn brand_similarity(query: &str, candidate: &str) -> f64 {
    let q = brand_core(query);
    let c = brand_core(candidate);
    if q.is_empty() || c.is_empty() { return 0.0; }
    if q == c { return 1.0; }
    let longer = c.chars().count().max(q.chars().count()) as f64;
    let shorter = c.chars().count().min(q.chars().count()) as f64;
    let tightness = shorter / longer;
    if c.starts_with(&q) || q.starts_with(&c) { return 0.90 + 0.08 * tightness; }
    if c.contains(&q) || q.contains(&c) { return 0.72 + 0.18 * tightness; }
    (strsim::jaro_winkler(&q, &c).max(token_set_score(query, candidate)) * 0.80).min(0.80)
}

fn salt_similarity(query: &str, candidate: &str) -> f64 {
    if query.is_empty() || candidate.is_empty() { return 0.0; }
    if query == candidate { return 1.0; }
    let left: HashSet<&str> = query.split('+').collect();
    let right: HashSet<&str> = candidate.split('+').collect();
    let overlap = left.intersection(&right).count();
    if overlap == 0 { 0.0 } else { overlap as f64 / left.len().max(right.len()) as f64 }
}

fn extracted_ingredients(salts: &[String]) -> HashSet<String> {
    salts
        .iter()
        .flat_map(|salt| {
            let normalized = canonical_salt(salt);
            normalized.split('+').map(str::to_string).collect::<Vec<_>>()
        })
        .collect()
}

fn shares_ingredient(extracted: &HashSet<String>, candidate_key: &str) -> bool {
    candidate_key.split('+').any(|part| extracted.contains(part))
}

/// Brand-alias containment with a real boundary: prefix, suffix (including a
/// trailing strength) or exact match. A substring in the middle of an unrelated
/// name such as "sumo" inside "nimsumol" must never count as a match.
fn alias_match(query: &str, candidate_alias: &str) -> bool {
    if query.is_empty() || candidate_alias.is_empty() {
        return false;
    }
    let trimmed = candidate_alias.trim_end_matches(|ch: char| ch.is_ascii_digit());
    candidate_alias == query
        || candidate_alias.starts_with(query)
        || candidate_alias.ends_with(query)
        || trimmed.ends_with(query)
        || candidate_alias
            .split_whitespace()
            .any(|token| token.trim_end_matches(|ch: char| ch.is_ascii_digit()).ends_with(query))
        || query.starts_with(candidate_alias)
}

fn short_brand_allowed(query_core: &str, candidate: &Medicine) -> bool {
    let length = query_core.chars().count();
    if !(3..=5).contains(&length) {
        return true;
    }
    let alias = compact_brand(&candidate.brand_core_alias);
    let name = compact_brand(&candidate.brand_name);
    alias_match(query_core, &alias)
        || alias_match(query_core, &name)
        || alias_match(query_core, &candidate.brand_core_alias)
        || alias_match(query_core, &candidate.brand_name)
        || strsim::levenshtein(query_core, &alias) <= 1
        || strsim::levenshtein(query_core, &name) <= 1
}

fn scan(
    status: ResolutionStatus,
    plain_category: Option<String>,
    purpose_en: Option<String>,
    extracted: Option<StripExtraction>,
    top_scores: Vec<ScoreDebug>,
) -> ScanResult {
    ScanResult {
        status,
        plain_category,
        purpose_en,
        explanation_localized: None,
        provider_used: String::new(),
        model_used: String::new(),
        fallback_attempts: 0,
        extracted,
        top_scores,
        identified_by_salt_only: false,
        diagnostics: None,
    }
}

/// The zero-guess answer: English copy plus the bundled offline translation.
/// The pipeline fills `headline_localized` for the selected language.
fn not_sure(
    reason: NotSureReason,
    extraction: Option<StripExtraction>,
    top_scores: Vec<ScoreDebug>,
) -> ScanResult {
    let info = build_not_sure(reason, "en", None);
    scan(ResolutionStatus::NotSure(info), None, None, extraction, top_scores)
}

fn not_in_database(extraction: &StripExtraction, top_scores: Vec<ScoreDebug>) -> ScanResult {
    not_sure(
        NotSureReason::NotInDatabase {
            extracted_brand: extraction.brand_text.clone(),
            extracted_salts: extraction.salt_text.clone().unwrap_or_default(),
        },
        Some(extraction.clone()),
        top_scores,
    )
}

/// True when two photos read active ingredients that share nothing at all.
/// That is a different medicine, not a torn-strip hand-off, so it must abstain.
fn conflicting_photo_summary(extractions: &[StripExtraction]) -> Option<String> {
    let sets: Vec<(usize, HashSet<String>)> = extractions
        .iter()
        .enumerate()
        .filter_map(|(index, extraction)| {
            let mut ingredients = extracted_ingredients(
                &extraction.salt_text.clone().unwrap_or_default(),
            );
            if ingredients.is_empty() {
                if let Some(composition) = &extraction.composition_text {
                    ingredients = extracted_ingredients(&[composition.clone()]);
                }
            }
            if ingredients.is_empty() {
                None
            } else {
                Some((index, ingredients))
            }
        })
        .collect();
    for left in 0..sets.len() {
        for right in left + 1..sets.len() {
            if sets[left].1.is_disjoint(&sets[right].1) {
                return Some(format!(
                    "Photo {} and Photo {} disagree on active salt.",
                    sets[left].0 + 1,
                    sets[right].0 + 1
                ));
            }
        }
    }
    None
}

/// Merge up to three photos, letting the most confident read lead: its brand
/// text comes first and its confidence represents the session. Empty or
/// unreadable sides contribute nothing instead of dragging the result down.
fn merge_extractions(extractions: &[StripExtraction]) -> StripExtraction {
    let mut ordered: Vec<&StripExtraction> = extractions.iter().collect();
    ordered.sort_by(|left, right| {
        right
            .confidence
            .partial_cmp(&left.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut brands: Vec<String> = Vec::new();
    let mut compositions: Vec<String> = Vec::new();
    let mut salts: Vec<String> = Vec::new();
    let mut strengths: Vec<String> = Vec::new();
    let push_unique = |target: &mut Vec<String>, value: &str| {
        let trimmed = value.trim();
        if !trimmed.is_empty()
            && !target
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            target.push(trimmed.to_string());
        }
    };
    for extraction in &ordered {
        if let Some(brand) = extraction.brand_text.as_deref() {
            push_unique(&mut brands, brand);
        }
        if let Some(composition) = extraction.composition_text.as_deref() {
            push_unique(&mut compositions, composition);
        }
        for salt in extraction.salt_text.clone().unwrap_or_default() {
            push_unique(&mut salts, &salt);
        }
        for strength in &extraction.strengths {
            push_unique(&mut strengths, strength);
        }
    }

    // " + " keeps multi-salt compositions parseable by `canonical_salt`; a
    // plain space would merge two ingredients into one bogus token.
    let composition_text = if compositions.is_empty() {
        let mut parts = salts.clone();
        parts.extend(strengths.clone());
        parts.join(" + ")
    } else {
        compositions.join(" + ")
    };
    let readable: Vec<&&StripExtraction> = ordered.iter().filter(|e| e.has_text()).collect();
    let confidence = if readable.is_empty() {
        ordered
            .iter()
            .map(|e| e.confidence)
            .fold(1.0_f64, f64::min)
    } else {
        readable
            .iter()
            .map(|e| e.confidence)
            .fold(0.0_f64, f64::max)
    };
    let quality_issue = readable
        .iter()
        .map(|e| e.quality_issue.as_str())
        .find(|quality| *quality != "none")
        .or_else(|| ordered.iter().map(|e| e.quality_issue.as_str()).find(|q| *q != "none"))
        .unwrap_or("none")
        .to_string();

    StripExtraction {
        brand_text: if brands.is_empty() { None } else { Some(brands.join(" ")) },
        composition_text: if composition_text.is_empty() {
            None
        } else {
            Some(composition_text)
        },
        quality_issue,
        confidence,
        is_cut_or_partial: ordered.iter().any(|e| e.is_cut_or_partial),
        salt_text: if salts.is_empty() { None } else { Some(salts) },
        strengths,
    }
}

/// Resolve one photo or merged front/back photos against medicines.db.
///
/// Never guesses: torn, conflicting, low-confidence and unknown strips all
/// return `ResolutionStatus::NotSure` with coaching instead of a medicine.
pub fn resolve(conn: &Connection, extractions: &[StripExtraction]) -> Result<ScanResult> {
    if let Some(summary) = conflicting_photo_summary(extractions) {
        let merged = merge_extractions(extractions);
        return Ok(not_sure(
            NotSureReason::ConflictingPhotos { summary },
            Some(merged),
            Vec::new(),
        ));
    }

    let merged = merge_extractions(extractions);
    let brand_text = merged.brand_text.clone().unwrap_or_default();
    let composition_text = merged.composition_text.clone().unwrap_or_default();
    let salt_texts = merged.salt_text.clone().unwrap_or_default();
    let quality_issue = merged.quality_issue.as_str();
    let confidence = merged.confidence;

    // A blurred/glared read with nothing usable is answered locally.
    if quality_issue != "none" && quality_issue != "cut_off" && confidence < 0.55 {
        return Ok(not_sure(
            NotSureReason::BlurryOrTooFar,
            Some(merged),
            Vec::new(),
        ));
    }
    if brand_text.trim().is_empty() && composition_text.trim().is_empty() {
        return Ok(not_sure(
            NotSureReason::BlurryOrTooFar,
            Some(merged),
            Vec::new(),
        ));
    }

    let brand_tokens: Vec<String> = normalize_brand(&brand_text)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if composition_text.trim().is_empty()
        && salt_texts.is_empty()
        && !brand_tokens.is_empty()
        && brand_tokens.iter().all(|token| token.chars().count() < 3)
    {
        if quality_issue != "none" {
            return Ok(not_sure(
                NotSureReason::BlurryOrTooFar,
                Some(merged),
                Vec::new(),
            ));
        }
        return Ok(scan(
            ResolutionStatus::FlipStripRequired {
                candidates: Vec::new(),
                prompt: format!(
                    "Only the short fragment \"{}\" is readable. Photograph the full strip name or its composition side before use.",
                    brand_text.trim()
                ),
            },
            None,
            None,
            Some(merged),
            Vec::new(),
        ));
    }

    let salt_key = canonical_salt(&composition_text);
    let release_text = format!("{brand_text} {composition_text}");
    let release = release_type(&release_text);
    let explicit_release = release_marker(&release_text).is_some();
    let query_ingredients = extracted_ingredients(&salt_texts);
    let core_alias = brand_core_alias(&brand_text);

    let ids = candidate_ids(conn, &brand_text, &composition_text);
    if ids.is_empty() {
        return Ok(not_in_database(&merged, Vec::new()));
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let columns = medicine_columns(conn);
    let sql = format!("SELECT {columns} FROM brands WHERE id IN ({placeholders})");
    let mut stmt = conn.prepare(&sql)?;
    let mut candidates: Vec<Medicine> = stmt
        .query_map(rusqlite::params_from_iter(ids.iter()), row_to_medicine)?
        .filter_map(|row| row.ok())
        .collect();

    // Hard Guard 3: zero active-ingredient overlap is an immediate disqualifier.
    if !query_ingredients.is_empty() {
        candidates.retain(|candidate| shares_ingredient(&query_ingredients, &candidate.canonical_salt_key));
    }
    // Hard Guard 2: short brand names need exact/prefix/near-identical aliases.
    if !core_alias.is_empty() {
        candidates.retain(|candidate| short_brand_allowed(&compact_brand(&core_alias), candidate));
    }

    for candidate in &mut candidates {
        let query_alias = compact_brand(&core_alias);
        let candidate_alias = compact_brand(&candidate.brand_core_alias);
        let alias_hit = alias_match(&query_alias, &candidate_alias)
            || alias_match(&query_alias, &candidate.brand_core_alias)
            || normalize_brand(&candidate.brand_name) == normalize_brand(&brand_text);
        let brand = if alias_hit { 1.0 } else { brand_similarity(&brand_text, &candidate.brand_name) };
        let salt = salt_similarity(&salt_key, &candidate.canonical_salt_key);
        let strength_release = if release == candidate.release_type {
            1.0
        } else if explicit_release {
            0.0
        } else {
            // No marker was printed: release is unknown, so it is neutral.
            1.0
        };
        let consensus = 0.05 * (candidate.source_count.clamp(0, 4) as f64 / 4.0);
        candidate.score = 0.50 * brand + 0.35 * salt + 0.10 * strength_release + consensus;
    }
    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });
    let top_scores: Vec<ScoreDebug> = candidates
        .iter()
        .take(3)
        .map(|candidate| ScoreDebug {
            brand_name: candidate.brand_name.clone(),
            score: candidate.score,
        })
        .collect();

    // Torn-strip suffix guard: a cut brand with no printed salt that matches
    // several different compositions must ask for the back side, never pick.
    if merged.is_cut_or_partial && salt_texts.is_empty() {
        if let Some(top) = candidates.first() {
            let mut variants = vec![top.brand_name.clone()];
            let mut seen_salts = HashSet::new();
            seen_salts.insert(top.canonical_salt_key.clone());
            for candidate in candidates.iter().skip(1) {
                let scores_close = (top.score - candidate.score).abs() < 0.18;
                if scores_close && seen_salts.insert(candidate.canonical_salt_key.clone()) {
                    variants.push(candidate.brand_name.clone());
                }
                if variants.len() >= 4 {
                    break;
                }
            }
            if variants.len() > 1 {
                return Ok(not_sure(
                    NotSureReason::TornStripAmbiguous {
                        possible_variants: variants,
                    },
                    Some(merged),
                    top_scores,
                ));
            }
        }
    }

    // Calibrated confidence floor. A clearly printed salt on a torn foil back is
    // allowed through (salt-only resolution), everything else abstains.
    if confidence < 0.60 && salt_texts.is_empty() {
        return Ok(not_sure(
            NotSureReason::LowConfidence {
                partial_text_seen: merged.brand_text.clone(),
            },
            Some(merged),
            top_scores,
        ));
    }

    let competitor = candidates.first().and_then(|top| {
        candidates
            .iter()
            .skip(1)
            .find(|candidate| candidate.canonical_salt_key != top.canonical_salt_key)
    });
    let exact_alias_top = candidates.first().is_some_and(|top| {
        compact_brand(&top.brand_core_alias) == compact_brand(&core_alias)
    });
    let exact_alias_runner = competitor.is_some_and(|runner| {
        compact_brand(&runner.brand_core_alias) == compact_brand(&core_alias)
    });
    if let (Some(top), Some(runner_up)) = (candidates.first(), competitor) {
        if !(exact_alias_top && !exact_alias_runner)
            && (top.score - runner_up.score).abs() / top.score.max(0.01) < 0.12
            && top.canonical_salt_key != runner_up.canonical_salt_key
        {
            return Ok(scan(
                ResolutionStatus::FlipStripRequired {
                    candidates: vec![top.clone(), runner_up.clone()],
                    prompt: format!(
                        "The strip reads \"{}\". This looks like {} or {}. Turn the strip over and photograph the full name before use.",
                        brand_text, top.brand_name, runner_up.brand_name
                    ),
                },
                None,
                None,
                Some(merged),
                top_scores,
            ));
        }
    }

    // Back-side-only: salt and release are the entire identity. This path is
    // checked before the brand floor because no brand text exists to score.
    if brand_text.trim().is_empty() {
        let medicine = candidates.first().cloned();
        let generic = generic_for(conn, &salt_key, &release)?;
        let (category, purpose) = if let Some(medicine) = &medicine {
            (Some(medicine.plain_category.clone()), Some(medicine.common_use_en.clone()))
        } else {
            (None, None)
        };
        let mut result = scan(
            ResolutionStatus::Verified {
                medicine,
                generic_alternative: generic,
            },
            category,
            purpose,
            Some(merged),
            top_scores,
        );
        result.identified_by_salt_only = true;
        return Ok(result);
    }

    // Hard Guard 1: never verify below the floor. With printed salt evidence the
    // calibrated floor is 0.68; a brand-only read (or a torn fragment) keeps the
    // 0.65 recovery floor, because its score has no salt term to lift it.
    let brand_only = salt_key.is_empty() && salt_texts.is_empty();
    let verify_floor = if brand_only || merged.is_cut_or_partial {
        0.65
    } else {
        0.68
    };
    let top_ok = candidates.first().is_some_and(|top| {
        if top.score < verify_floor {
            return false;
        }
        if brand_only && brand_similarity(&brand_text, &top.brand_name) < 0.60 {
            return false;
        }
        true
    });
    if !top_ok {
        let strict: Vec<Medicine> = candidates
            .iter()
            .filter(|candidate| {
                join_key(&candidate.canonical_salt_key, &candidate.release_type)
                    == join_key(&salt_key, &release)
            })
            .cloned()
            .collect();
        if let Some(medicine) = strict.first() {
            let generic = generic_for(conn, &salt_key, &release)?;
            let (category, purpose) = (
                Some(medicine.plain_category.clone()),
                Some(medicine.common_use_en.clone()),
            );
            let mut result = scan(
                ResolutionStatus::Verified {
                    medicine: None,
                    generic_alternative: generic,
                },
                category,
                purpose,
                Some(merged),
                top_scores,
            );
            result.identified_by_salt_only = true;
            return Ok(result);
        }
        return Ok(not_in_database(&merged, top_scores));
    }

    let medicine = candidates.first().cloned().unwrap();
    let generic = generic_for(conn, &medicine.canonical_salt_key, &medicine.release_type)?;
    Ok(scan(
        ResolutionStatus::Verified {
            medicine: Some(medicine.clone()),
            generic_alternative: generic,
        },
        Some(medicine.plain_category),
        Some(medicine.common_use_en),
        Some(merged),
        top_scores,
    ))
}
