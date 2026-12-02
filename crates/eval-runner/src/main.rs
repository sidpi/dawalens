//! Round 1 provider benchmark: run real strip photos through the same pipeline
//! the phone uses and report accuracy, safety and latency per provider.

mod bench;
mod cli;
mod report;
mod stress;
mod truth;

use clap::Parser;

use cli::{Args, ProviderArg};

fn main() {
    if let Err(error) = run() {
        eprintln!("eval-runner: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = Args::parse();

    // Calibration mode: no provider key and no database are needed.
    if args.synthesize_stress {
        let out = args
            .stress_out
            .clone()
            .ok_or_else(|| "--synthesize-stress needs --stress-out <dir>".to_string())?;
        let written = stress::synthesize(&args.images, &out)?;
        println!(
            "Wrote {} synthetic stress photos (poor_light, glare_foil, blurry, torn_cut) to {}",
            written.len(),
            out.display()
        );
        return Ok(());
    }

    // Validate the provider configuration before any network call.
    args.resolved_model()?;
    args.resolved_base_url()?;
    let api_key = read_api_key(&args)?;

    if !args.images.is_dir() {
        return Err(format!(
            "{} is not a directory; pass the folder of strip photos with --images <dir>",
            args.images.display()
        ));
    }

    let truth_rows = truth::load(&args.ground_truth)?;
    if truth_rows.is_empty() {
        return Err(format!(
            "{} has no ground-truth rows",
            args.ground_truth.display()
        ));
    }

    let mut harness = bench::Harness::new(&args, api_key)?;
    let total = truth_rows.len();
    eprintln!(
        "Benchmarking {total} photos with {} ({}) at {} rpm",
        args.provider_label(),
        harness.model(),
        args.rpm.max(1)
    );

    // Current-thread runtime: the SQLite connection stays on this thread and is
    // never sent across workers while a vision call is in flight.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("cannot start async runtime: {error}"))?;

    let mut outcomes = Vec::with_capacity(total);
    for (index, row) in truth_rows.into_iter().enumerate() {
        eprintln!(
            "[{}/{total}] {} ({})",
            index + 1,
            row.filename(),
            row.photo_type.as_str()
        );
        let outcome = runtime.block_on(harness.run_row(row, &args.images));
        eprintln!(
            "    -> {} · {} ms · {} retries",
            outcome.verdict.label(),
            outcome.latency_ms,
            outcome.retries
        );
        outcomes.push(outcome);
    }

    let markdown = report::render(&args, &outcomes);
    println!("{markdown}");

    if let Some(path) = &args.out {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            }
        }
        std::fs::write(path, &markdown)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        eprintln!("Report written to {}", path.display());
    }

    if let Some(path) = &args.json_out {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            }
        }
        let json = report::render_report_json(&args, &outcomes);
        std::fs::write(path, &json)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        eprintln!("JSON report written to {}", path.display());
    }

    Ok(())
}

fn read_api_key(args: &Args) -> Result<String, String> {
    let name = args.api_key_env_name();
    let value = std::env::var(&name).unwrap_or_default();
    if !value.trim().is_empty() {
        return Ok(value.trim().to_string());
    }

    let example = match args.provider {
        ProviderArg::Gemini => "export GEMINI_API_KEY=\"your-key\"",
        ProviderArg::Opencode => "export OPENCODE_API_KEY=\"your-key\"",
        ProviderArg::Custom => "export CUSTOM_API_KEY=\"your-key\"",
    };
    Err(format!(
        "no API key found: environment variable `{name}` is empty.\n  \
         Set it first:  {example}\n  \
         Or point the harness at another variable:  --api-key-env MY_KEY_VAR"
    ))
}
