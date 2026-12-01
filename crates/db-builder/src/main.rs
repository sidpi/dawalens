use std::path::PathBuf;

use clap::Parser;
use core_matcher::normalizer::{canonical_salt, normalize_brand, release_type};
use core_matcher::resolver::init_schema;
use rusqlite::{params, Connection};
use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Error)]
enum BuildError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("csv: {0}")]
    Csv(#[from] csv::Error),
    #[error("db: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("matcher: {0}")]
    Matcher(#[from] core_matcher::DawaError),
}

type Result<T> = std::result::Result<T, BuildError>;

#[derive(Parser)]
#[command(name = "db-builder", about = "Build medicines.db from brand and Janaushadhi CSVs")]
struct Args {
    #[arg(long, default_value = "data/sample_50_indian_medicines.csv")]
    brands: PathBuf,
    #[arg(long, default_value = "data/sample_janaushadhi.csv")]
    generics: PathBuf,
    #[arg(long, default_value = "data/medicines.db")]
    out: PathBuf,
}

#[derive(Debug, Deserialize)]
struct BrandRow {
    brand_name: String,
    manufacturer: String,
    price_inr: f64,
    pack_size: String,
    raw_composition: String,
    #[serde(default)]
    release_type: String,
    dosage_form: String,
    therapeutic_class: String,
    plain_category: String,
    common_use_en: String,
}

#[derive(Debug, Deserialize)]
struct GenericRow {
    drug_code: String,
    generic_name: String,
    canonical_composition: String,
    #[serde(default)]
    release_type: String,
    dosage_form: String,
    unit_size: String,
    mrp_inr: f64,
}

fn run(args: Args) -> Result<()> {
    match std::fs::remove_file(&args.out) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }

    let mut conn = Connection::open(&args.out)?;
    init_schema(&conn)?;
    let tx = conn.transaction()?;

    let mut brand_count = 0;
    for (i, row) in csv::Reader::from_path(&args.brands)?
        .deserialize::<BrandRow>()
        .enumerate()
    {
        let row = row?;
        let id = i as i64 + 1;
        let norm = normalize_brand(&row.brand_name);
        let release = if row.release_type.trim().is_empty() {
            release_type(&row.raw_composition)
        } else {
            row.release_type.trim().to_uppercase()
        };
        let key = canonical_salt(&row.raw_composition);
        tx.execute(
            "INSERT INTO brands (id, brand_name, brand_name_norm, manufacturer, price_inr,
             pack_size, canonical_salt_key, raw_composition, release_type, dosage_form,
             therapeutic_class, plain_category, common_use_en)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id,
                row.brand_name,
                norm,
                row.manufacturer,
                row.price_inr,
                row.pack_size,
                key,
                row.raw_composition,
                release,
                row.dosage_form,
                row.therapeutic_class,
                row.plain_category,
                row.common_use_en
            ],
        )?;
        tx.execute(
            "INSERT INTO brands_fts (rowid, brand_name_norm, raw_composition) VALUES (?1, ?2, ?3)",
            params![id, norm, row.raw_composition],
        )?;
        brand_count += 1;
    }

    let mut generic_count = 0;
    for row in csv::Reader::from_path(&args.generics)?.deserialize::<GenericRow>() {
        let row = row?;
        let release = if row.release_type.trim().is_empty() {
            release_type(&row.canonical_composition)
        } else {
            row.release_type.trim().to_uppercase()
        };
        tx.execute(
            "INSERT INTO janaushadhi_generics (drug_code, generic_name, canonical_salt_key,
             release_type, dosage_form, unit_size, mrp_inr) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.drug_code,
                row.generic_name,
                canonical_salt(&row.canonical_composition),
                release,
                row.dosage_form,
                row.unit_size,
                row.mrp_inr
            ],
        )?;
        generic_count += 1;
    }

    tx.commit()?;
    println!(
        "Wrote {} brands and {} Janaushadhi generics to {}",
        brand_count,
        generic_count,
        args.out.display()
    );
    Ok(())
}

fn main() {
    let args = Args::parse();
    if let Err(e) = run(args) {
        eprintln!("db-builder: {e}");
        std::process::exit(1);
    }
}
