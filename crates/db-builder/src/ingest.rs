//! Streaming ingest: parse -> clean -> classify -> dedupe -> bulk load.
//!
//! Built for the 253k-row Kaggle exports: one pass per file, no per-row
//! allocations beyond the row itself, a single transaction for the whole load
//! and one FTS rebuild at the end.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Instant;

use core_matcher::normalizer::{canonical_salt, normalize_brand, release_type};
use core_matcher::resolver::init_schema;
use rusqlite::{params, Connection};

use crate::classify::{default_use, plain_category};
use crate::clean::{condense_uses, dosage_form, parse_price};
use crate::columns::{index_of, norm_header, Layout};

pub struct BuildRequest {
    pub brand_files: Vec<PathBuf>,
    pub uses_files: Vec<PathBuf>,
    pub generic_files: Vec<PathBuf>,
    pub out: PathBuf,
    pub db_version_out: PathBuf,
    pub version_label: String,
    pub category: String,
    pub compress: bool,
    pub limit: Option<usize>,
}

#[derive(Default)]
pub struct Stats {
    pub raw_rows: usize,
    pub csv_errors: usize,
    pub skipped_empty_brand: usize,
    pub filtered_by_category: usize,
    pub duplicates: usize,
    pub enriched: usize,
}

pub struct Report {
    pub stats: Stats,
    pub inserted: usize,
    pub discontinued: usize,
    pub generics: usize,
    pub generics_matched: usize,
    pub coverage: Vec<(String, usize)>,
    pub db_bytes: u64,
    pub zst_bytes: Option<u64>,
    pub elapsed_ms: u128,
}

struct Candidate {
    brand: String,
    brand_norm: String,
    manufacturer: Option<String>,
    price: Option<f64>,
    pack: String,
    salt_key: String,
    raw_composition: String,
    release: String,
    form: String,
    therapeutic: Option<String>,
    category: String,
    use_en: String,
    drug_category: String,
    discontinued: bool,
    quality: u8,
}

struct UsesInfo {
    uses: String,
    therapeutic: String,
}

struct GenericRow {
    code: String,
    name: String,
    salt_key: String,
    release: String,
    form: String,
    unit: String,
    mrp: Option<f64>,
}

fn field<'a>(record: &'a csv::StringRecord, index: Option<usize>) -> &'a str {
    index.and_then(|i| record.get(i)).unwrap_or("")
}

fn is_truthy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "1" | "discontinued"
    )
}

/// Read one CSV and hand every record to `visit`. BOM, quoting and ragged
/// rows are tolerated; a bad record is counted instead of aborting the build.
fn for_each_record<F>(path: &Path, mut visit: F) -> Result<(usize, usize), String>
where
    F: FnMut(&Layout, &csv::StringRecord),
{
    let file = File::open(path).map_err(|error| format!("open {}: {error}", path.display()))?;
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(BufReader::new(file));
    let mut records = reader.records();
    let header = records
        .next()
        .ok_or_else(|| format!("{} is empty", path.display()))?
        .map_err(|error| format!("{} header: {error}", path.display()))?;
    let header: Vec<String> = header.iter().map(str::to_string).collect();
    let layout = Layout::detect(&header).map_err(|error| format!("{}: {error}", path.display()))?;

    let mut rows = 0usize;
    let mut errors = 0usize;
    for record in records {
        match record {
            Ok(record) => {
                visit(&layout, &record);
                rows += 1;
            }
            Err(_) => errors += 1,
        }
    }
    Ok((rows, errors))
}

/// `name -> uses/therapeutic class` from the side-effects export.
fn load_uses(files: &[PathBuf]) -> HashMap<String, UsesInfo> {
    let mut map: HashMap<String, UsesInfo> = HashMap::new();
    for file in files {
        let result = for_each_record(file, |layout, record| {
            let brand = field(record, Some(layout.brand)).trim();
            if brand.is_empty() {
                return;
            }
            let cells: Vec<&str> = layout
                .uses
                .iter()
                .map(|index| field(record, Some(*index)))
                .collect();
            let uses = condense_uses(&cells).unwrap_or_default();
            let therapeutic = field(record, layout.therapeutic_class).trim().to_string();
            if uses.is_empty() && therapeutic.is_empty() {
                return;
            }
            map.entry(normalize_brand(brand)).or_insert(UsesInfo {
                uses,
                therapeutic,
            });
        });
        if let Err(error) = result {
            eprintln!("db-builder: skipping uses file: {error}");
        }
    }
    map
}

fn read_generics(files: &[PathBuf]) -> Result<Vec<GenericRow>, String> {
    let mut rows = Vec::new();
    for file in files {
        let file_handle =
            File::open(file).map_err(|error| format!("open {}: {error}", file.display()))?;
        let mut reader = csv::ReaderBuilder::new()
            .flexible(true)
            .trim(csv::Trim::All)
            .from_reader(BufReader::new(file_handle));
        let headers: Vec<String> = reader
            .headers()
            .map_err(|error| format!("{} header: {error}", file.display()))?
            .iter()
            .map(|cell| norm_header(cell))
            .collect();
        let code = index_of(&headers, &["drugcode", "code", "id"]);
        let name = index_of(&headers, &["genericname", "name", "brandname"]);
        let composition = index_of(
            &headers,
            &["canonicalcomposition", "composition", "salt", "saltcomposition"],
        );
        let release = index_of(&headers, &["releasetype", "release"]);
        let form = index_of(&headers, &["dosageform", "form"]);
        let unit = index_of(&headers, &["unitsize", "packsize"]);
        let mrp = index_of(&headers, &["mrpinr", "mrp", "price"]);
        for record in reader.records() {
            let record = match record {
                Ok(record) => record,
                Err(_) => continue,
            };
            let composition_text = field(&record, composition);
            if field(&record, name).is_empty() || composition_text.trim().is_empty() {
                continue;
            }
            let explicit = field(&record, release).trim().to_uppercase();
            rows.push(GenericRow {
                code: field(&record, code).to_string(),
                name: field(&record, name).to_string(),
                salt_key: canonical_salt(composition_text),
                release: if explicit.is_empty() {
                    release_type(composition_text)
                } else {
                    explicit
                },
                form: field(&record, form).to_string(),
                unit: field(&record, unit).to_string(),
                mrp: parse_price(field(&record, mrp)),
            });
        }
    }
    Ok(rows)
}

fn dedupe_key(brand_norm: &str, salt_key: &str, release: &str, pack: &str) -> String {
    let pack: String = pack
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!("{brand_norm}\u{1}{salt_key}\u{1}{release}\u{1}{pack}")
}

fn collect_brands(
    request: &BuildRequest,
    uses: &HashMap<String, UsesInfo>,
    stats: &mut Stats,
) -> Result<Vec<Candidate>, String> {
    let mut best: HashMap<String, Candidate> = HashMap::new();
    for file in &request.brand_files {
        let (rows, errors) =
            for_each_record(file, |layout, record| {
                stats.raw_rows += 1;
                if let Some(limit) = request.limit {
                    if stats.raw_rows > limit {
                        return;
                    }
                }

                let brand = field(record, Some(layout.brand)).trim();
                if brand.is_empty() {
                    stats.skipped_empty_brand += 1;
                    return;
                }

                let comp1 = field(record, layout.comp1).trim();
                let comp2 = field(record, layout.comp2).trim();
                let mut raw_composition = comp1.to_string();
                if !comp2.is_empty() {
                    if !raw_composition.is_empty() {
                        raw_composition.push_str(" + ");
                    }
                    raw_composition.push_str(comp2);
                }

                let pack = field(record, layout.pack).trim();
                // Release markers live in the brand name and pack label
                // ("Glycomet 500 SR Tablet" / "strip of 20 tablet sr").
                let release = {
                    let explicit = field(record, layout.release).trim().to_uppercase();
                    if explicit.is_empty() {
                        release_type(&format!("{} {} {}", brand, pack, raw_composition))
                    } else {
                        explicit
                    }
                };
                let info = uses.get(&normalize_brand(brand));
                let uses_text = info.map(|entry| entry.uses.as_str()).unwrap_or("");
                let therapeutic = field(record, layout.therapeutic_class)
                    .trim()
                    .to_string();
                let therapeutic = if therapeutic.is_empty() {
                    info.map(|entry| entry.therapeutic.clone()).unwrap_or_default()
                } else {
                    therapeutic
                };

                let drug_category = {
                    let raw = field(record, layout.drug_category).trim();
                    if raw.is_empty() {
                        "unknown".to_string()
                    } else {
                        raw.to_ascii_lowercase()
                    }
                };
                let wanted = request.category.trim().to_ascii_lowercase();
                if wanted != "all" && !wanted.is_empty() && drug_category != wanted {
                    stats.filtered_by_category += 1;
                    return;
                }

                let salt_key = canonical_salt(&raw_composition);
                let category = {
                    let explicit = field(record, layout.plain_category).trim();
                    if explicit.is_empty() {
                        plain_category(&salt_key, uses_text, &therapeutic).to_string()
                    } else {
                        explicit.to_string()
                    }
                };
                let use_en = {
                    let explicit = field(record, layout.common_use).trim();
                    if explicit.is_empty() {
                        let condensed = condense_uses(&[uses_text]).unwrap_or_default();
                        if condensed.is_empty() {
                            default_use(&category).to_string()
                        } else {
                            condensed
                        }
                    } else {
                        explicit.to_string()
                    }
                };
                if !uses_text.is_empty() {
                    stats.enriched += 1;
                }

                let price = parse_price(field(record, layout.price));
                let discontinued = is_truthy(field(record, layout.discontinued));
                let form = dosage_form(pack, brand, field(record, layout.dosage_form));

                let quality = u8::from(!discontinued) * 4
                    + u8::from(price.is_some()) * 2
                    + u8::from(!raw_composition.is_empty());

                let brand_norm = normalize_brand(brand);
                let key = dedupe_key(&brand_norm, &salt_key, &release, pack);
                let candidate = Candidate {
                    brand: brand.to_string(),
                    brand_norm,
                    manufacturer: {
                        let value = field(record, layout.manufacturer).trim();
                        (!value.is_empty()).then(|| value.to_string())
                    },
                    price,
                    pack: pack.to_string(),
                    salt_key,
                    raw_composition,
                    release,
                    form,
                    therapeutic: (!therapeutic.is_empty()).then_some(therapeutic),
                    category,
                    use_en,
                    drug_category,
                    discontinued,
                    quality,
                };

                match best.get(&key) {
                    Some(existing) if existing.quality >= candidate.quality => {
                        stats.duplicates += 1;
                    }
                    Some(_) => {
                        stats.duplicates += 1;
                        best.insert(key, candidate);
                    }
                    None => {
                        best.insert(key, candidate);
                    }
                }
            })?;
        stats.csv_errors += errors;
        eprintln!(
            "db-builder: read {} rows from {} ({errors} bad records)",
            rows,
            file.display()
        );
    }

    let mut rows: Vec<Candidate> = best.into_values().collect();
    rows.sort_by(|a, b| {
        a.brand_norm
            .cmp(&b.brand_norm)
            .then_with(|| a.salt_key.cmp(&b.salt_key))
            .then_with(|| a.release.cmp(&b.release))
            .then_with(|| a.pack.cmp(&b.pack))
    });
    Ok(rows)
}

fn compress(out: &Path) -> Result<(PathBuf, u64), String> {
    let zst = PathBuf::from(format!("{}.zst", out.display()));
    let mut input = File::open(out).map_err(|error| format!("open {}: {error}", out.display()))?;
    let mut output =
        File::create(&zst).map_err(|error| format!("create {}: {error}", zst.display()))?;
    // Level 12 is within ~1 MB of level 19 on this data and many times faster.
    zstd::stream::copy_encode(&mut input, &mut output, 12)
        .map_err(|error| format!("zstd: {error}"))?;
    let bytes = std::fs::metadata(&zst).map_err(|error| error.to_string())?.len();
    Ok((zst, bytes))
}

pub fn run(request: &BuildRequest) -> Result<Report, String> {
    let started = Instant::now();
    let mut stats = Stats::default();

    let uses = load_uses(&request.uses_files);
    if !request.uses_files.is_empty() && uses.is_empty() {
        eprintln!("db-builder: no uses text loaded, falling back to class rules");
    }
    let generics = read_generics(&request.generic_files)?;
    let brands = collect_brands(request, &uses, &mut stats)?;
    if brands.is_empty() {
        return Err("no rows survived parsing; check --brands and --category".to_string());
    }

    if let Some(parent) = request.out.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    match std::fs::remove_file(&request.out) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }

    let mut conn = Connection::open(&request.out).map_err(|error| error.to_string())?;
    init_schema(&conn).map_err(|error| error.to_string())?;
    // Bulk-load pragmas: the file is thrown away and rebuilt every time.
    conn.execute_batch(
        "PRAGMA synchronous = OFF;
         PRAGMA journal_mode = MEMORY;
         PRAGMA temp_store = MEMORY;",
    )
    .map_err(|error| error.to_string())?;

    let mut discontinued = 0usize;
    let mut coverage: HashMap<String, usize> = HashMap::new();
    let generic_keys: HashSet<(String, String)> = generics
        .iter()
        .map(|row| (row.salt_key.clone(), row.release.clone()))
        .collect();
    let mut generics_matched = 0usize;

    {
        let tx = conn.transaction().map_err(|error| error.to_string())?;
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO brands (id, brand_name, brand_name_norm, manufacturer, price_inr,
                     pack_size, canonical_salt_key, raw_composition, release_type, dosage_form,
                     therapeutic_class, plain_category, common_use_en, drug_category,
                     is_discontinued)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                )
                .map_err(|error| error.to_string())?;
            for (index, row) in brands.iter().enumerate() {
                if row.discontinued {
                    discontinued += 1;
                }
                *coverage.entry(row.category.clone()).or_insert(0) += 1;
                if generic_keys.contains(&(row.salt_key.clone(), row.release.clone())) {
                    generics_matched += 1;
                }
                insert
                    .execute(params![
                        index as i64 + 1,
                        row.brand,
                        row.brand_norm,
                        row.manufacturer,
                        row.price,
                        row.pack,
                        row.salt_key,
                        row.raw_composition,
                        row.release,
                        row.form,
                        row.therapeutic,
                        row.category,
                        row.use_en,
                        row.drug_category,
                        i64::from(row.discontinued),
                    ])
                    .map_err(|error| format!("insert {}: {error}", row.brand))?;
            }
        }
        // External-content FTS is rebuilt once, after every row exists.
        tx.execute("INSERT INTO brands_fts (brands_fts) VALUES ('rebuild')", [])
            .map_err(|error| error.to_string())?;
        for generic in &generics {
            tx.execute(
                "INSERT OR REPLACE INTO janaushadhi_generics (drug_code, generic_name,
                 canonical_salt_key, release_type, dosage_form, unit_size, mrp_inr)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    generic.code,
                    generic.name,
                    generic.salt_key,
                    generic.release,
                    generic.form,
                    generic.unit,
                    generic.mrp
                ],
            )
            .map_err(|error| error.to_string())?;
        }
        tx.commit().map_err(|error| error.to_string())?;
    }

    // Reclaim the FTS shadow pages and hand a compact, read-only-friendly file
    // to the packager.
    conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA optimize; VACUUM;")
        .map_err(|error| error.to_string())?;
    drop(conn);

    let db_bytes = std::fs::metadata(&request.out)
        .map_err(|error| error.to_string())?
        .len();
    let zst_bytes = if request.compress {
        Some(compress(&request.out)?.1)
    } else {
        None
    };

    std::fs::write(&request.db_version_out, request.version_label.as_bytes())
        .map_err(|error| format!("write version file: {error}"))?;

    let mut coverage: Vec<(String, usize)> = coverage.into_iter().collect();
    coverage.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    Ok(Report {
        inserted: brands.len(),
        stats,
        discontinued,
        generics: generics.len(),
        generics_matched,
        coverage,
        db_bytes,
        zst_bytes,
        elapsed_ms: started.elapsed().as_millis(),
    })
}
