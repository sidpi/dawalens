//! Build `medicines.db` from Indian medicine CSVs.
//!
//! The 253k-row Kaggle exports are read once, cleaned, classified, deduped and
//! bulk-loaded in one transaction; the FTS index is rebuilt afterwards and the
//! file is vacuumed so it stays small enough to embed in the Android APK.
//!
//! Column names are auto-detected, so the same binary ingests the A-Z Kaggle
//! export, the usage/side-effects export and the hand-written sample CSVs.

mod classify;
mod clean;
mod columns;
mod ingest;

use std::path::PathBuf;

use clap::Parser;

use ingest::BuildRequest;

#[derive(Parser)]
#[command(
    name = "db-builder",
    about = "Build medicines.db from Indian medicine CSVs (Kaggle A-Z export, Janaushadhi)"
)]
struct Args {
    /// Brand CSV file(s) or directories, e.g. data/raw/kaggle_az_india
    #[arg(long, num_args = 1.., default_value = "data/raw/kaggle_az_india")]
    brands: Vec<PathBuf>,

    /// Optional uses/therapeutic-class CSV(s) joined by medicine name
    #[arg(long, num_args = 1.., default_value = "data/raw/kaggle_all_india")]
    uses: Vec<PathBuf>,

    /// PMBJP Janaushadhi generic CSV(s)
    #[arg(long, num_args = 1.., default_value = "data/sample_janaushadhi.csv")]
    generics: Vec<PathBuf>,

    /// Output database
    #[arg(long, default_value = "src-tauri/resources/medicines.db")]
    out: PathBuf,

    /// Where the mobile bootstrap version marker is written
    #[arg(long, default_value = "src-tauri/resources/db_version.txt")]
    db_version_out: PathBuf,

    /// Version marker bundled with the app; bumping it replaces the phone's DB
    #[arg(long, default_value = "v3-kaggle-253k")]
    version_label: String,

    /// all | allopathy | ayurveda | homeopathy ... (matches the dataset's type)
    #[arg(long, default_value = "all")]
    category: String,

    /// Also write `<out>.zst` for the compressed mobile bundle
    #[arg(long)]
    compress: bool,

    /// Stop after N raw rows (smoke tests on the 89 MB export)
    #[arg(long)]
    limit: Option<usize>,
}

fn expand_csvs(paths: &[PathBuf], role: &str, required: bool) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(path)
                .map_err(|error| format!("{role}: read {}: {error}", path.display()))?
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|candidate| {
                    candidate.is_file()
                        && candidate
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
                })
                .collect();
            found.sort();
            if found.is_empty() && required {
                return Err(format!(
                    "{role}: no CSV files inside {} — download the dataset there first",
                    path.display()
                ));
            }
            files.extend(found);
        } else if path.is_file() {
            files.push(path.clone());
        } else if required {
            return Err(format!("{role}: {} does not exist", path.display()));
        }
    }
    Ok(files)
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn main() {
    let args = Args::parse();
    let request = BuildRequest {
        brand_files: match expand_csvs(&args.brands, "brands", true) {
            Ok(files) => files,
            Err(error) => fail(&error),
        },
        uses_files: expand_csvs(&args.uses, "uses", false).unwrap_or_default(),
        generic_files: expand_csvs(&args.generics, "generics", false).unwrap_or_default(),
        out: args.out.clone(),
        db_version_out: args.db_version_out.clone(),
        version_label: args.version_label.clone(),
        category: args.category.clone(),
        compress: args.compress,
        limit: args.limit,
    };

    let report = match ingest::run(&request) {
        Ok(report) => report,
        Err(error) => fail(&error),
    };

    println!("DawaLens database build");
    println!("  output        : {} ({})", request.out.display(), human(report.db_bytes));
    if let Some(bytes) = report.zst_bytes {
        println!(
            "  compressed    : {}.zst ({})",
            request.out.display(),
            human(bytes)
        );
    }
    println!("  version label : {}", request.version_label);
    println!("  rows read     : {}", report.stats.raw_rows);
    println!("  rows inserted : {}", report.inserted);
    println!(
        "  dropped       : {} duplicates, {} filtered by --category, {} empty brand, {} bad records",
        report.stats.duplicates,
        report.stats.filtered_by_category,
        report.stats.skipped_empty_brand,
        report.stats.csv_errors
    );
    println!(
        "  enriched      : {} rows gained uses text",
        report.stats.enriched
    );
    println!(
        "  discontinued  : {} rows kept (last in duplicate preference)",
        report.discontinued
    );
    println!("  Janaushadhi   : {} generics", report.generics);
    if report.inserted > 0 {
        println!(
            "  generic match : {:.1}% of brands join a PMBJP generic on salt+release",
            100.0 * report.generics_matched as f64 / report.inserted as f64
        );
    }
    println!("  coverage:");
    for (category, count) in &report.coverage {
        println!(
            "    {:<26} {:>7}  {:>5.1}%",
            category,
            count,
            100.0 * *count as f64 / report.inserted as f64
        );
    }
    println!("  elapsed       : {} ms", report.elapsed_ms);
}

fn fail(message: &str) -> ! {
    eprintln!("db-builder: {message}");
    std::process::exit(1);
}
