use std::time::{Instant, SystemTime, UNIX_EPOCH};

use core_matcher::normalizer::{canonical_salt, normalize_brand, release_type};
use core_matcher::resolver::{candidate_ids, init_schema};
use rusqlite::{params, Connection};

const ROWS: usize = 250_000;

struct SaltDef {
    salt: &'static str,
    brand: &'static str,
    category: &'static str,
    purpose: &'static str,
}

const SALTS: &[SaltDef] = &[
    SaltDef { salt: "Telmisartan", brand: "Telma", category: "Blood Pressure (BP)", purpose: "High blood pressure" },
    SaltDef { salt: "Metformin HCl", brand: "Glycomet", category: "Sugar (Diabetes)", purpose: "Blood sugar" },
    SaltDef { salt: "Amlodipine", brand: "Amlong", category: "Blood Pressure (BP)", purpose: "High blood pressure" },
    SaltDef { salt: "Atorvastatin", brand: "Atorva", category: "Cholesterol", purpose: "High cholesterol" },
    SaltDef { salt: "Paracetamol", brand: "Dolo", category: "Fever / Pain", purpose: "Fever or body pain" },
    SaltDef { salt: "Pantoprazole", brand: "Pan", category: "Acidity / Gas", purpose: "Acidity" },
    SaltDef { salt: "Levothyroxine Sodium", brand: "Thyronorm", category: "Thyroid", purpose: "Underactive thyroid" },
    SaltDef { salt: "Aspirin", brand: "Ecosprin", category: "Heart / Blood Thinner", purpose: "Prevents clots" },
    SaltDef { salt: "Azithromycin", brand: "Azithral", category: "Antibiotic (Infection)", purpose: "Bacterial infection" },
    SaltDef { salt: "Montelukast", brand: "Montair", category: "Allergy / Cold", purpose: "Allergy" },
];

const STRENGTHS: &[&str] = &[
    "5mg", "10mg", "20mg", "25mg", "40mg", "50mg", "75mg", "100mg", "500mg", "650mg",
];
const SUFFIXES: &[&str] = &[
    "", " SR", " H", "-H", "-D", "-GP 1", "-GP 2", "-LC", " Duo", " Forte",
];
const MAKERS: &[&str] = &[
    "Glenmark", "USV", "Micro Labs", "Cipla", "Sun Pharma", "Abbott",
];

fn synthetic_row(i: usize) -> (String, String) {
    let salt = &SALTS[i % SALTS.len()];
    let strength = STRENGTHS[(i / SALTS.len()) % STRENGTHS.len()];
    let suffix = SUFFIXES[(i / (SALTS.len() * STRENGTHS.len())) % SUFFIXES.len()];
    let brand = format!("{} {}{}", salt.brand, strength, suffix);
    let release = if suffix.contains("SR") { " SR" } else { "" };
    (brand, format!("{} {}{}", salt.salt, strength, release))
}

#[test]
#[ignore = "250k-row synthetic latency benchmark"]
fn benchmark_250k_rows() {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!(
        "dawalens_bench_{}_{}.db",
        std::process::id(),
        nanos
    ));
    let mut conn = Connection::open(&path).unwrap();
    init_schema(&conn).unwrap();

    let rows_start = Instant::now();
    {
        let tx = conn.transaction().unwrap();
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO brands (id, brand_name, brand_name_norm, manufacturer, price_inr,
                     pack_size, canonical_salt_key, raw_composition, release_type, dosage_form,
                     therapeutic_class, plain_category, common_use_en)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                )
                .unwrap();
            for i in 0..ROWS {
                let (brand, composition) = synthetic_row(i);
                let salt = &SALTS[i % SALTS.len()];
                insert
                    .execute(params![
                        i as i64 + 1,
                        brand,
                        normalize_brand(&brand),
                        MAKERS[i % MAKERS.len()],
                        10.0 + (i % 500) as f64,
                        "10 tablets",
                        canonical_salt(&composition),
                        composition,
                        release_type(&brand),
                        "Tablet",
                        "Synthetic",
                        salt.category,
                        salt.purpose,
                    ])
                    .unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let rows_ms = rows_start.elapsed().as_secs_f64() * 1000.0;

    // External-content FTS: build the trigram index after the rows exist.
    let index_start = Instant::now();
    conn.execute("INSERT INTO brands_fts (brands_fts) VALUES ('rebuild')", [])
        .unwrap();
    let index_ms = index_start.elapsed().as_secs_f64() * 1000.0;
    let size_mb = std::fs::metadata(&path).unwrap().len() as f64 / (1024.0 * 1024.0);

    let mut queries: Vec<(String, String)> = Vec::new();
    for i in 0..30 {
        queries.push((synthetic_row(i * 7919).0, String::new()));
    }
    for fragment in [
        "comet GP 2",
        "lma-H",
        "comet GP 1",
        "lma 40",
        "glycomet GP",
        "telma 40",
        "metformin 500",
        "torva 10",
        "olo 650",
        "anta 40",
    ] {
        queries.push((fragment.to_string(), String::new()));
    }
    for i in 0..10 {
        queries.push((String::new(), synthetic_row(i * 104729).1));
    }

    let mut samples = Vec::with_capacity(queries.len());
    for (brand, composition) in &queries {
        let started = Instant::now();
        let _ = candidate_ids(&conn, brand, composition);
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = samples[samples.len() / 2];
    let p95 = samples[(samples.len() as f64 * 0.95) as usize];

    println!(
        "250k benchmark: db_size_mb={:.2} rows_insert_ms={:.1} index_build_ms={:.1} p50_ms={:.3} p95_ms={:.3}",
        size_mb, rows_ms, index_ms, p50, p95
    );

    drop(conn);
    let _ = std::fs::remove_file(&path);
}
