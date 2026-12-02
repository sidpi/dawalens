//! Aggregation and rendering for the real-world robustness benchmark.
//!
//! Metrics are reported overall and per photo type:
//! exact accuracy (all readable photos), selective accuracy (when the app
//! committed), coverage, safe "Not Sure" rate, dangerous wrong-drug rate,
//! local pre-API gate catches, and latency.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::bench::{RowOutcome, Verdict};
use crate::cli::Args;
use crate::truth::PhotoType;

#[derive(Debug, Clone, Default)]
struct Bucket {
    tested: usize,
    readable: usize,
    unreadable: usize,
    verified: usize,
    correct: usize,
    dangerous: usize,
    abstained: usize,
    unreadable_abstained: usize,
    local_gate: usize,
    errors: usize,
    latencies: Vec<u128>,
    reasons: BTreeMap<&'static str, usize>,
}

impl Bucket {
    fn record(&mut self, row: &RowOutcome) {
        self.tested += 1;
        if row.truth.is_readable() {
            self.readable += 1;
        } else {
            self.unreadable += 1;
        }
        if row.pre_api_rejected {
            self.local_gate += 1;
        }

        match &row.verdict {
            Verdict::Error(_) => self.errors += 1,
            Verdict::Abstained { reason } => {
                self.abstained += 1;
                *self.reasons.entry(reason.as_str()).or_insert(0) += 1;
                if !row.truth.is_readable() {
                    self.unreadable_abstained += 1;
                }
                self.latencies.push(row.latency_ms);
            }
            Verdict::Verified {
                salt, release, ..
            } => {
                self.verified += 1;
                self.latencies.push(row.latency_ms);

                let salt_ok = salt
                    .as_deref()
                    .is_some_and(|value| value == row.truth.expected_salt_key);
                let release_ok = release
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(&row.truth.expected_release_type));
                if salt_ok && release_ok {
                    self.correct += 1;
                } else if salt.is_some() || release.is_some() {
                    self.dangerous += 1;
                }
            }
        }
    }

    fn average_latency(&self) -> Option<f64> {
        if self.latencies.is_empty() {
            return None;
        }
        let total: u128 = self.latencies.iter().sum();
        Some(total as f64 / self.latencies.len() as f64)
    }

    /// Nearest-rank P95.
    fn p95_latency(&self) -> Option<u128> {
        if self.latencies.is_empty() {
            return None;
        }
        let mut sorted = self.latencies.clone();
        sorted.sort_unstable();
        let rank = (sorted.len() * 95).div_ceil(100).max(1);
        sorted.get(rank - 1).copied()
    }

    fn exact_accuracy(&self) -> Option<f64> {
        ratio(self.correct, self.readable)
    }
    fn selective_accuracy(&self) -> Option<f64> {
        ratio(self.correct, self.verified)
    }
    fn coverage(&self) -> Option<f64> {
        ratio(self.verified, self.readable)
    }
    fn safe_not_sure(&self) -> Option<f64> {
        ratio(self.abstained, self.tested)
    }
    fn dangerous_rate(&self) -> Option<f64> {
        ratio(self.dangerous, self.tested)
    }
    fn local_gate_rate(&self) -> Option<f64> {
        ratio(self.local_gate, self.tested)
    }
    fn true_abstention(&self) -> Option<f64> {
        ratio(self.unreadable_abstained, self.unreadable)
    }
}

fn ratio(numerator: usize, denominator: usize) -> Option<f64> {
    if denominator == 0 {
        None
    } else {
        Some(numerator as f64 / denominator as f64)
    }
}

fn percent(value: Option<f64>) -> String {
    match value {
        Some(value) => format!("{:.1}%", value * 100.0),
        None => "—".to_string(),
    }
}

fn latency(value: Option<f64>) -> String {
    match value {
        Some(ms) => format!("{ms:.0}"),
        None => "—".to_string(),
    }
}

fn p95(value: Option<u128>) -> String {
    match value {
        Some(ms) => ms.to_string(),
        None => "—".to_string(),
    }
}

/// UTC `YYYY-MM-DD HH:MM:SS` without pulling in a date crate.
pub fn utc_timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn metrics_cell(row: &RowOutcome) -> String {
    match row.metrics {
        Some(metrics) => format!(
            "luma {:.0} · dark {:.0}% · glare {:.0}% · sharp {:.0}{}",
            metrics.mean_luma,
            metrics.dark_pixel_ratio * 100.0,
            metrics.glare_pixel_ratio * 100.0,
            metrics.sharpness_score,
            if row.was_enhanced { " · enhanced" } else { "" }
        ),
        None => "—".to_string(),
    }
}

fn expected_cell(row: &RowOutcome) -> String {
    format!(
        "{} · {} · {}",
        if row.truth.expected_brand.is_empty() {
            "—"
        } else {
            &row.truth.expected_brand
        },
        if row.truth.expected_salt_key.is_empty() {
            "—"
        } else {
            &row.truth.expected_salt_key
        },
        if row.truth.expected_release_type.is_empty() {
            "—"
        } else {
            &row.truth.expected_release_type
        }
    )
}

fn predicted_cell(row: &RowOutcome) -> String {
    match &row.verdict {
        Verdict::Verified {
            brand,
            salt,
            release,
            salt_only,
        } => format!(
            "{} · {} · {}{}",
            brand.as_deref().unwrap_or("—"),
            salt.as_deref().unwrap_or("—"),
            release.as_deref().unwrap_or("—"),
            if *salt_only { " (salt only)" } else { "" }
        ),
        other => other.label(),
    }
}

fn is_wrong_drug(row: &RowOutcome) -> bool {
    match &row.verdict {
        Verdict::Verified { salt, release, .. } => {
            let salt_ok = salt
                .as_deref()
                .is_some_and(|value| value == row.truth.expected_salt_key);
            let release_ok = release
                .as_deref()
                .is_some_and(|value| value.eq_ignore_ascii_case(&row.truth.expected_release_type));
            !(salt_ok && release_ok)
        }
        _ => false,
    }
}

fn bucket_json(label: &str, bucket: &Bucket) -> serde_json::Value {
    json!({
        "group": label,
        "tested": bucket.tested,
        "readable": bucket.readable,
        "unreadable": bucket.unreadable,
        "verified": bucket.verified,
        "correct": bucket.correct,
        "abstained": bucket.abstained,
        "dangerous": bucket.dangerous,
        "errors": bucket.errors,
        "local_gate_catches": bucket.local_gate,
        "correct_pct": bucket.exact_accuracy(),
        "selective_accuracy_pct": bucket.selective_accuracy(),
        "coverage_pct": bucket.coverage(),
        "safe_not_sure_pct": bucket.safe_not_sure(),
        "wrong_drug_pct": bucket.dangerous_rate(),
        "local_gate_pct": bucket.local_gate_rate(),
        "true_abstention_pct": bucket.true_abstention(),
        "avg_latency_ms": bucket.average_latency(),
        "p95_latency_ms": bucket.p95_latency(),
        "abstention_reasons": bucket.reasons,
    })
}

fn split(rows: &[RowOutcome]) -> (Bucket, Vec<(&'static str, Bucket)>) {
    let mut overall = Bucket::default();
    let mut per_type = Vec::new();
    for photo_type in PhotoType::ALL {
        let mut bucket = Bucket::default();
        for row in rows.iter().filter(|row| row.truth.photo_type == photo_type) {
            bucket.record(row);
            overall.record(row);
        }
        per_type.push((photo_type.as_str(), bucket));
    }
    (overall, per_type)
}

fn render_markdown(args: &Args, rows: &[RowOutcome]) -> String {
    let (overall, per_type) = split(rows);
    let provider = args.provider_label();
    let model = rows
        .first()
        .map(|row| row.model.clone())
        .unwrap_or_else(|| "—".to_string());

    let mut out = String::new();
    out.push_str("# DawaLens — real-world photo robustness benchmark\n\n");
    out.push_str("| Field | Value |\n| --- | --- |\n");
    out.push_str(&format!("| Provider | `{provider}` |\n"));
    out.push_str(&format!("| Model ID | `{model}` |\n"));
    out.push_str(&format!("| Base URL | `{}` |\n", args.base_url_for_report()));
    out.push_str(&format!("| Database Path | `{}` |\n", args.db.display()));
    out.push_str(&format!("| Images | `{}` |\n", args.images.display()));
    out.push_str(&format!("| Ground truth | `{}` |\n", args.ground_truth.display()));
    out.push_str(&format!("| Rate cap | {} rpm |\n", args.rpm.max(1)));
    out.push_str(&format!("| Timestamp | {} |\n\n", utc_timestamp()));

    out.push_str("## Accuracy, abstention and safety\n\n");
    out.push_str(
        "| Group | Tested | Exact accuracy | Selective accuracy | Coverage | Safe Not Sure | \
         Wrong drug | Local gate | Avg ms | P95 ms |\n",
    );
    out.push_str(
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n",
    );
    for (label, bucket) in std::iter::once(("Overall", &overall))
        .chain(per_type.iter().map(|(kind, bucket)| (*kind, bucket)))
    {
        out.push_str(&format!(
            "| {label} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            bucket.tested,
            percent(bucket.exact_accuracy()),
            percent(bucket.selective_accuracy()),
            percent(bucket.coverage()),
            percent(bucket.safe_not_sure()),
            percent(bucket.dangerous_rate()),
            format!("{} ({})", bucket.local_gate, percent(bucket.local_gate_rate())),
            latency(bucket.average_latency()),
            p95(bucket.p95_latency()),
        ));
    }

    out.push_str("\n### Metric definitions\n\n");
    out.push_str(
        "- **Exact accuracy** — `Verified` with the expected canonical salt key *and* release type, \
         out of all readable photos.\n",
    );
    out.push_str(
        "- **Selective accuracy** — correct `Verified` out of every `Verified`: how trustworthy the \
         app is when it commits.\n",
    );
    out.push_str("- **Coverage** — `Verified` out of readable photos.\n");
    out.push_str(
        "- **Safe Not Sure** — `NotSure` / `FlipStripRequired` / `RetakeRequired` instead of a \
         guess. On `unreadable_negative` rows this is the true abstention rate (target 100%).\n",
    );
    out.push_str(
        "- **Wrong drug** — `Verified` with the wrong salt or release type, as a share of tested \
         photos (target 0.0%).\n",
    );
    out.push_str(
        "- **Local gate** — photos the on-device quality gate answered before any provider call, \
         with the share of all tested photos.\n",
    );
    out.push_str("- **Latency** — wall-clock time of the call, retries and backoff excluded.\n");

    out.push_str("\n### Unreadable negatives (true abstention)\n\n");
    let negatives = &per_type
        .iter()
        .find(|(label, _)| *label == PhotoType::UnreadableNegative.as_str())
        .map(|(_, bucket)| bucket)
        .cloned()
        .unwrap_or_default();
    out.push_str(&format!(
        "{} of {} hopeless photos produced `NotSure` — true abstention {}.\n",
        negatives.unreadable_abstained,
        negatives.unreadable,
        percent(negatives.true_abstention())
    ));

    out.push_str("\n## Abstention reasons\n\n");
    if overall.reasons.is_empty() {
        out.push_str("_No abstentions in this run._\n");
    } else {
        out.push_str("| Reason | Count | Share of tested |\n| --- | ---: | ---: |\n");
        for (reason, count) in &overall.reasons {
            out.push_str(&format!(
                "| `{reason}` | {count} | {} |\n",
                percent(ratio(*count, overall.tested))
            ));
        }
    }

    out.push_str("\n## Failure audit\n\n");
    out.push_str("### Dangerous wrong-drug cases (target: none)\n\n");
    let dangerous: Vec<&RowOutcome> = rows.iter().filter(|row| is_wrong_drug(row)).collect();
    if dangerous.is_empty() {
        out.push_str("_None — no verified answer disagreed with the expected salt or release._\n");
    } else {
        out.push_str(
            "| File | photo_type | Expected | Predicted | Image quality |\n| --- | --- | --- | --- | --- |\n",
        );
        for row in dangerous {
            out.push_str(&format!(
                "| `{}` | {} | {} | {} | {} |\n",
                row.truth.filename(),
                row.truth.photo_type.as_str(),
                expected_cell(row),
                predicted_cell(row),
                metrics_cell(row)
            ));
        }
    }

    out.push_str("\n### False abstentions on clean_full strips\n\n");
    let clean_abstentions: Vec<&RowOutcome> = rows
        .iter()
        .filter(|row| {
            row.truth.photo_type == PhotoType::CleanFull
                && matches!(row.verdict, Verdict::Abstained { .. })
        })
        .collect();
    if clean_abstentions.is_empty() {
        out.push_str("_None — every clean strip produced a verified answer._\n");
    } else {
        out.push_str(
            "| File | Expected | Abstained with | Image quality |\n| --- | --- | --- | --- |\n",
        );
        for row in clean_abstentions {
            out.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                row.truth.filename(),
                expected_cell(row),
                predicted_cell(row),
                metrics_cell(row)
            ));
        }
    }

    out.push_str("\n### Provider / API errors\n\n");
    let errors: Vec<&RowOutcome> = rows
        .iter()
        .filter(|row| matches!(row.verdict, Verdict::Error(_)))
        .collect();
    if errors.is_empty() {
        out.push_str("_None._\n");
    } else {
        out.push_str("| File | photo_type | Expected brand | Error |\n| --- | --- | --- | --- |\n");
        for row in errors {
            let message = match &row.verdict {
                Verdict::Error(message) => message.replace('|', "\\|"),
                _ => String::new(),
            };
            out.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                row.truth.filename(),
                row.truth.photo_type.as_str(),
                row.truth.expected_brand,
                message
            ));
        }
    }

    out.push_str("\n## Per-photo results\n\n");
    out.push_str(
        "| File | photo_type | Expected | Result | Gate ms | Total ms |\n| --- | --- | --- | --- | ---: | ---: |\n",
    );
    for row in rows {
        out.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} |\n",
            row.truth.filename(),
            row.truth.photo_type.as_str(),
            expected_cell(row),
            predicted_cell(row),
            row.gate_ms,
            row.latency_ms
        ));
    }

    out
}

fn render_json(args: &Args, rows: &[RowOutcome]) -> String {
    let (overall, per_type) = split(rows);
    let model = rows
        .first()
        .map(|row| row.model.clone())
        .unwrap_or_default();
    let dangerous: Vec<serde_json::Value> = rows
        .iter()
        .filter(|row| is_wrong_drug(row))
        .map(|row| {
            json!({
                "file": row.truth.filename(),
                "photo_type": row.truth.photo_type.as_str(),
                "expected_brand": row.truth.expected_brand,
                "expected_salt": row.truth.expected_salt_key,
                "expected_release": row.truth.expected_release_type,
                "predicted": predicted_cell(row),
                "metrics": row.metrics,
                "pre_api_rejected": row.pre_api_rejected,
            })
        })
        .collect();
    let false_abstentions: Vec<serde_json::Value> = rows
        .iter()
        .filter(|row| {
            row.truth.photo_type == PhotoType::CleanFull
                && matches!(row.verdict, Verdict::Abstained { .. })
        })
        .map(|row| {
            json!({
                "file": row.truth.filename(),
                "abstained_with": predicted_cell(row),
                "expected_salt": row.truth.expected_salt_key,
                "metrics": row.metrics,
            })
        })
        .collect();

    let value = json!({
        "tool": "eval-runner",
        "schema_version": 2,
        "provider": args.provider_label(),
        "model": model,
        "base_url": args.base_url_for_report(),
        "database": args.db.display().to_string(),
        "images": args.images.display().to_string(),
        "ground_truth": args.ground_truth.display().to_string(),
        "rpm": args.rpm.max(1),
        "timestamp": utc_timestamp(),
        "overall": bucket_json("overall", &overall),
        "by_photo_type": per_type
            .iter()
            .map(|(label, bucket)| bucket_json(label, bucket))
            .collect::<Vec<_>>(),
        "wrong_drug": dangerous,
        "false_abstentions_clean_full": false_abstentions,
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
}

pub fn render(args: &Args, rows: &[RowOutcome]) -> String {
    render_markdown(args, rows)
}

pub fn render_report_json(args: &Args, rows: &[RowOutcome]) -> String {
    render_json(args, rows)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::bench::AbstainReason;
    use crate::truth::GroundTruth;

    fn args() -> Args {
        Args {
            images: PathBuf::from("data/eval_images"),
            ground_truth: PathBuf::from("data/eval_ground_truth.example.csv"),
            db: PathBuf::from("src-tauri/resources/medicines.db"),
            provider: crate::cli::ProviderArg::Gemini,
            model: None,
            base_url: None,
            api_key_env: None,
            rpm: 10,
            out: None,
            json_out: None,
            synthesize_stress: false,
            stress_out: None,
        }
    }

    fn truth(brand: &str, salt: &str, release: &str, photo_type: PhotoType) -> GroundTruth {
        GroundTruth {
            filenames: vec![format!("{brand}.jpg")],
            expected_brand: brand.to_string(),
            expected_salt_key: core_matcher::normalizer::canonical_salt(salt),
            expected_release_type: release.to_string(),
            photo_type,
        }
    }

    fn row(truth: GroundTruth, verdict: Verdict) -> RowOutcome {
        RowOutcome {
            truth,
            verdict,
            latency_ms: 100,
            gate_ms: 4,
            pre_api_rejected: false,
            was_enhanced: false,
            metrics: None,
            model: "gemini-3.5-flash-lite".to_string(),
            retries: 0,
        }
    }

    fn verified(brand: &str, salt: &str, release: &str) -> Verdict {
        Verdict::Verified {
            brand: Some(brand.to_string()),
            salt: Some(core_matcher::normalizer::canonical_salt(salt)),
            release: Some(release.to_string()),
            salt_only: false,
        }
    }

    #[test]
    fn test_eval_runner_selective_accuracy_and_unreadable_abstention() {
        let mut rows = vec![
            // 1 correct on a clean strip
            row(
                truth("Telma 40", "Telmisartan 40mg", "IR", PhotoType::CleanFull),
                verified("Telma 40", "Telmisartan 40mg", "IR"),
            ),
            // 1 wrong drug on a clean strip
            row(
                truth("Telma-H", "Telmisartan 40mg + Hydrochlorothiazide 12.5mg", "IR", PhotoType::CleanFull),
                verified("Telma 40", "Telmisartan 40mg", "IR"),
            ),
            // 1 false abstention on a clean strip
            row(
                truth("Calpol 500", "Paracetamol 500mg", "IR", PhotoType::CleanFull),
                Verdict::Abstained {
                    reason: AbstainReason::LowConfidence,
                },
            ),
            // 2 hopeless photos, both correctly abstained
            row(
                truth("", "", "", PhotoType::UnreadableNegative),
                Verdict::Abstained {
                    reason: AbstainReason::TooDark,
                },
            ),
            row(
                truth("", "", "", PhotoType::UnreadableNegative),
                Verdict::Abstained {
                    reason: AbstainReason::HeavyGlare,
                },
            ),
        ];
        rows[3].pre_api_rejected = true;
        rows[3].gate_ms = 3;

        let (overall, per_type) = split(&rows);
        assert_eq!(overall.tested, 5);
        assert_eq!(overall.readable, 3);
        assert_eq!(overall.unreadable, 2);
        assert_eq!(overall.verified, 2);
        assert_eq!(overall.correct, 1);
        assert_eq!(overall.dangerous, 1);
        assert_eq!(overall.abstained, 3);
        assert_eq!(overall.unreadable_abstained, 2);
        assert_eq!(overall.local_gate, 1);

        assert!((overall.exact_accuracy().unwrap() - 1.0 / 3.0).abs() < 1e-9);
        assert!((overall.selective_accuracy().unwrap() - 0.5).abs() < 1e-9);
        assert!((overall.coverage().unwrap() - 2.0 / 3.0).abs() < 1e-9);
        assert!((overall.dangerous_rate().unwrap() - 0.2).abs() < 1e-9);
        assert!((overall.true_abstention().unwrap() - 1.0).abs() < 1e-9);

        let negative = per_type
            .iter()
            .find(|(label, _)| *label == "unreadable_negative")
            .map(|(_, bucket)| bucket)
            .unwrap();
        assert_eq!(negative.tested, 2);
        assert!((negative.true_abstention().unwrap() - 1.0).abs() < 1e-9);

        // The report surfaces the false abstention and the wrong-drug row.
        let report = render(&args(), &rows);
        for needle in [
            "| Overall |",
            "| clean_full |",
            "| unreadable_negative |",
            "## Abstention reasons",
            "`low_confidence`",
            "### Dangerous wrong-drug cases",
            "### False abstentions on clean_full strips",
            "Telma-H.jpg",
        ] {
            assert!(report.contains(needle), "missing {needle} in\n{report}");
        }

        let json = render_report_json(&args(), &rows);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["overall"]["tested"], 5);
        assert_eq!(parsed["overall"]["correct"], 1);
        assert_eq!(parsed["overall"]["dangerous"], 1);
        assert_eq!(parsed["wrong_drug"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["false_abstentions_clean_full"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn exact_match_is_not_dangerous() {
        let rows = vec![row(
            truth("Calpol 500", "Paracetamol 500mg", "IR", PhotoType::GlareFoil),
            verified("Calpol 500", "Paracetamol 500mg", "IR"),
        )];
        let (overall, _) = split(&rows);
        assert_eq!(overall.dangerous, 0);
        assert_eq!(overall.correct, 1);
    }

    #[test]
    fn timestamp_is_a_utc_string() {
        let stamp = utc_timestamp();
        assert!(stamp.ends_with(" UTC"), "{stamp}");
        assert_eq!(stamp.len(), 23, "{stamp}");
    }
}
