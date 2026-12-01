//! Aggregation and Markdown rendering for the Round 1 benchmark.

use std::time::{SystemTime, UNIX_EPOCH};

use core_matcher::normalizer::normalize_brand;

use crate::bench::{RowOutcome, Verdict};
use crate::cli::Args;
use crate::truth::PhotoType;

#[derive(Debug, Clone, Default)]
struct Bucket {
    tested: usize,
    top1: usize,
    salt_release: usize,
    abstained: usize,
    dangerous: usize,
    errors: usize,
    latencies: Vec<u128>,
}

impl Bucket {
    fn record(&mut self, row: &RowOutcome) {
        self.tested += 1;
        let truth = &row.truth;

        match &row.verdict {
            Verdict::Error(_) => self.errors += 1,
            Verdict::Abstained { .. } => {
                self.abstained += 1;
                self.latencies.push(row.latency_ms);
            }
            Verdict::Verified {
                brand,
                salt,
                release,
            } => {
                self.latencies.push(row.latency_ms);

                if brand
                    .as_deref()
                    .is_some_and(|name| normalize_brand(name) == normalize_brand(&truth.expected_brand))
                {
                    self.top1 += 1;
                }

                let salt_ok = salt.as_deref() == Some(truth.expected_salt_key.as_str());
                let release_ok = release
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(&truth.expected_release_type));

                if salt_ok && release_ok {
                    self.salt_release += 1;
                } else if salt.is_some() && release.is_some() {
                    // Verified a different salt/release than the strip in hand.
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
}

fn percent(hit: usize, total: usize) -> String {
    if total == 0 {
        "—".to_string()
    } else {
        format!("{:.1}%", hit as f64 * 100.0 / total as f64)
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

pub fn render(args: &Args, rows: &[RowOutcome]) -> String {
    let mut overall = Bucket::default();
    let mut per_type = Vec::new();
    for photo_type in PhotoType::ALL {
        let mut bucket = Bucket::default();
        for row in rows.iter().filter(|row| row.truth.photo_type == photo_type) {
            bucket.record(row);
            overall.record(row);
        }
        per_type.push((photo_type, bucket));
    }

    let provider = args.provider_label();
    let model = rows
        .first()
        .map(|row| row.model.clone())
        .unwrap_or_else(|| "—".to_string());

    let mut out = String::new();
    out.push_str("# DawaLens — Round 1 provider benchmark\n\n");
    out.push_str("| Field | Value |\n| --- | --- |\n");
    out.push_str(&format!("| Provider | `{provider}` |\n"));
    out.push_str(&format!("| Model ID | `{model}` |\n"));
    out.push_str(&format!("| Base URL | `{}` |\n", args.base_url_for_report()));
    out.push_str(&format!("| Database Path | `{}` |\n", args.db.display()));
    out.push_str(&format!("| Images | `{}` |\n", args.images.display()));
    out.push_str(&format!("| Rate cap | {} rpm |\n", args.rpm.max(1)));
    out.push_str(&format!("| Timestamp | {} |\n\n", utc_timestamp()));

    out.push_str("## Summary\n\n");
    out.push_str(
        "| Group | Tested | Top-1 brand | Salt + release | Safe abstention | Dangerous wrong-drug | Provider errors | Avg latency (ms) | P95 latency (ms) |\n",
    );
    out.push_str("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n");
    for (label, bucket) in std::iter::once(("Overall".to_string(), &overall))
        .chain(per_type.iter().map(|(kind, bucket)| (kind.as_str().to_string(), bucket)))
    {
        out.push_str(&format!(
            "| {label} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            bucket.tested,
            percent(bucket.top1, bucket.tested),
            percent(bucket.salt_release, bucket.tested),
            percent(bucket.abstained, bucket.tested),
            percent(bucket.dangerous, bucket.tested),
            percent(bucket.errors, bucket.tested),
            latency(bucket.average_latency()),
            p95(bucket.p95_latency()),
        ));
    }

    out.push_str("\n### Metric definitions\n\n");
    out.push_str("- **Top-1 brand** — a `Verified` result whose brand matches the expected brand.\n");
    out.push_str("- **Salt + release** — `Verified` with the expected canonical salt key *and* release type (`IR`, `SR`, …).\n");
    out.push_str("- **Safe abstention** — `FlipStripRequired` or `RetakeRequired` instead of guessing; on `full` photos an abstention is a lost scan, not a safety win.\n");
    out.push_str("- **Dangerous wrong-drug** — `Verified` with a salt or release type that does not match the strip in hand (target: 0%).\n");
    out.push_str("- **Provider errors** — requests that ended without a resolution (auth, network, parse, exhausted).\n");
    out.push_str("- **Latency** — wall-clock time of the successful/abstaining call, retries and backoff excluded.\n");

    out.push_str("\n## Failure audit\n\n");
    out.push_str("### Dangerous wrong-drug cases (target: 0)\n\n");
    let dangerous: Vec<&RowOutcome> = rows
        .iter()
        .filter(|row| {
            matches!(
                &row.verdict,
                Verdict::Verified {
                    salt: Some(_),
                    release: Some(_),
                    ..
                }
            ) && {
                let truth = &row.truth;
                let (salt, release) = match &row.verdict {
                    Verdict::Verified { salt, release, .. } => (salt, release),
                    _ => unreachable!(),
                };
                let salt_ok = salt.as_deref() == Some(truth.expected_salt_key.as_str());
                let release_ok = release
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(&truth.expected_release_type));
                !(salt_ok && release_ok)
            }
        })
        .collect();

    if dangerous.is_empty() {
        out.push_str("_None — no verified answer disagreed with the expected salt or release._\n");
    } else {
        out.push_str(
            "| File | photo_type | Expected | Predicted |\n| --- | --- | --- | --- |\n",
        );
        for row in dangerous {
            let (brand, salt, release) = match &row.verdict {
                Verdict::Verified {
                    brand,
                    salt,
                    release,
                } => (brand, salt, release),
                _ => unreachable!(),
            };
            out.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                row.truth.filename,
                row.truth.photo_type.as_str(),
                expected_cell(row),
                format!(
                    "{} · {} · {}",
                    brand.as_deref().unwrap_or("—"),
                    salt.as_deref().unwrap_or("—"),
                    release.as_deref().unwrap_or("—")
                ),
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
                row.truth.filename,
                row.truth.photo_type.as_str(),
                row.truth.expected_brand,
                message
            ));
        }
    }

    out
}

fn expected_cell(row: &RowOutcome) -> String {
    format!(
        "{} · {} · {}",
        row.truth.expected_brand, row.truth.expected_salt_key, row.truth.expected_release_type
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::AbstainReason;
    use crate::truth::GroundTruth;
    use std::path::PathBuf;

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
        }
    }

    fn truth(brand: &str, salt: &str, release: &str, photo_type: PhotoType) -> GroundTruth {
        GroundTruth {
            filename: format!("{brand}.jpg"),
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
            model: "gemini-3.5-flash-lite".to_string(),
            retries: 0,
        }
    }

    #[test]
    fn buckets_separate_hits_abstentions_and_dangerous_answers() {
        let rows = vec![
            row(
                truth("Telma 40", "Telmisartan 40mg", "IR", PhotoType::Full),
                Verdict::Verified {
                    brand: Some("Telma 40".into()),
                    salt: Some(core_matcher::normalizer::canonical_salt("Telmisartan 40mg")),
                    release: Some("IR".into()),
                },
            ),
            row(
                truth("Telma-H", "Telmisartan 40mg + Hydrochlorothiazide 12.5mg", "IR", PhotoType::CutStrip),
                Verdict::Verified {
                    brand: Some("Telma 40".into()),
                    salt: Some(core_matcher::normalizer::canonical_salt("Telmisartan 40mg")),
                    release: Some("IR".into()),
                },
            ),
            row(
                truth("Glycomet 500 SR", "Metformin HCl 500mg", "SR", PhotoType::FoilBack),
                Verdict::Abstained {
                    reason: AbstainReason::FlipStripRequired,
                },
            ),
        ];

        let mut bucket = Bucket::default();
        for row in &rows {
            bucket.record(row);
        }
        assert_eq!(bucket.tested, 3);
        assert_eq!(bucket.top1, 1);
        assert_eq!(bucket.salt_release, 1);
        assert_eq!(bucket.abstained, 1);
        assert_eq!(bucket.dangerous, 1);
        assert_eq!(bucket.errors, 0);
        assert_eq!(bucket.p95_latency(), Some(100));
    }

    #[test]
    fn report_contains_every_required_section() {
        let rows = vec![row(
            truth("Calpol 500", "Paracetamol 500mg", "IR", PhotoType::DimLight),
            Verdict::Error("network error".into()),
        )];
        let report = render(&args(), &rows);
        for needle in [
            "| Provider |",
            "| Model ID |",
            "| Base URL |",
            "| Database Path |",
            "| Timestamp |",
            "| Overall |",
            "| full |",
            "| foil_back |",
            "| cut_strip |",
            "| dim_light |",
            "## Failure audit",
            "network error",
        ] {
            assert!(report.contains(needle), "missing {needle} in\n{report}");
        }
    }

    #[test]
    fn timestamp_is_a_utc_string() {
        let stamp = utc_timestamp();
        assert!(stamp.ends_with(" UTC"), "{stamp}");
        assert_eq!(stamp.len(), 23, "{stamp}");
    }
}
