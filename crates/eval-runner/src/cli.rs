//! Command-line surface for the Round 1 provider benchmark.

use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use core_matcher::providers::{
    ProviderKind, DEFAULT_OPENCODE_BASE_URL, GEMINI_VISION_MODEL, OPENCODE_VISION_MODELS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ProviderArg {
    /// Google AI Studio (gemini-3.5-flash-lite and friends).
    Gemini,
    /// OpenCode Zen free vision models.
    Opencode,
    /// Any OpenAI-compatible chat-completions endpoint, driven by --base-url.
    Custom,
}

#[derive(Debug, Parser)]
#[command(
    name = "eval-runner",
    about = "Benchmark DawaLens strip recognition against a ground-truth CSV",
    after_help = "Example:\n  \
        cargo run -p eval-runner -- --images data/eval_images \\\n    \
        --ground-truth data/eval_ground_truth.example.csv --provider gemini\n\n\
        The report is always printed to stdout; add --out report.md and
    \
        --json-out report.json to keep it. Generate calibration photos first with
    \
        --synthesize-stress --stress-out data/eval_stress."
)]
pub struct Args {
    /// Folder holding the strip photos named in the ground-truth CSV.
    #[arg(long)]
    pub images: PathBuf,

    /// CSV with filename,expected_brand,expected_canonical_salt,expected_release_type,photo_type.
    #[arg(long = "ground-truth")]
    pub ground_truth: PathBuf,

    /// SQLite database produced by `db-builder`.
    #[arg(long, default_value = "src-tauri/resources/medicines.db")]
    pub db: PathBuf,

    /// Vision provider to benchmark.
    #[arg(long, value_enum, default_value_t = ProviderArg::Gemini)]
    pub provider: ProviderArg,

    /// Model override; defaults to the provider's first vision model.
    #[arg(long)]
    pub model: Option<String>,

    /// Endpoint override for OpenAI-compatible providers.
    #[arg(long = "base-url")]
    pub base_url: Option<String>,

    /// Env var holding the API key; defaults per provider.
    #[arg(long = "api-key-env")]
    pub api_key_env: Option<String>,

    /// Requests per minute cap; calls are spaced to stay under it.
    #[arg(long, default_value_t = 10)]
    pub rpm: u32,

    /// Also write the Markdown report to this path.
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// Also write the machine-readable JSON report to this path.
    #[arg(long = "json-out")]
    pub json_out: Option<PathBuf>,

    /// Generate synthetic poor_light / glare_foil / blurry / torn_cut variants
    /// from the photos in --images, then exit (no provider call is made).
    #[arg(long = "synthesize-stress", default_value_t = false)]
    pub synthesize_stress: bool,

    /// Destination folder for --synthesize-stress variants.
    #[arg(long = "stress-out")]
    pub stress_out: Option<PathBuf>,
}

impl Args {
    /// Which provider config entry the key belongs to.
    pub fn provider_kind(&self) -> ProviderKind {
        match self.provider {
            ProviderArg::Gemini => ProviderKind::Gemini,
            // A custom endpoint is the same OpenAI-compatible client with a
            // different base URL, so no second HTTP implementation is needed.
            ProviderArg::Opencode | ProviderArg::Custom => ProviderKind::OpenCodeZen,
        }
    }

    pub fn provider_label(&self) -> &'static str {
        match self.provider {
            ProviderArg::Gemini => "gemini",
            ProviderArg::Opencode => "opencode",
            ProviderArg::Custom => "custom",
        }
    }

    pub fn api_key_env_name(&self) -> String {
        if let Some(name) = &self.api_key_env {
            return name.trim().to_string();
        }
        match self.provider {
            ProviderArg::Gemini => "GEMINI_API_KEY",
            ProviderArg::Opencode => "OPENCODE_API_KEY",
            ProviderArg::Custom => "CUSTOM_API_KEY",
        }
        .to_string()
    }

    pub fn resolved_model(&self) -> Result<String, String> {
        if let Some(model) = self.model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
            return Ok(model.to_string());
        }
        match self.provider {
            ProviderArg::Gemini => Ok(GEMINI_VISION_MODEL.to_string()),
            ProviderArg::Opencode => Ok(OPENCODE_VISION_MODELS[0].to_string()),
            ProviderArg::Custom => Err(
                "--provider custom needs --model <model_id> (there is no default for a custom endpoint)"
                    .to_string(),
            ),
        }
    }

    pub fn resolved_base_url(&self) -> Result<Option<String>, String> {
        let override_url = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty());

        match self.provider {
            ProviderArg::Gemini => match override_url {
                Some(_) => Err(
                    "--base-url only applies to --provider opencode or custom; the Gemini endpoint is fixed"
                        .to_string(),
                ),
                None => Ok(None),
            },
            ProviderArg::Opencode => Ok(Some(
                override_url.unwrap_or(DEFAULT_OPENCODE_BASE_URL).to_string(),
            )),
            ProviderArg::Custom => override_url
                .map(|url| Some(url.to_string()))
                .ok_or_else(|| {
                    format!(
                        "--provider custom needs --base-url (for example {DEFAULT_OPENCODE_BASE_URL})"
                    )
                }),
        }
    }

    /// Base URL shown in the report header.
    pub fn base_url_for_report(&self) -> String {
        match self.resolved_base_url() {
            Ok(Some(url)) => url,
            Ok(None) => "fixed Google Generative Language endpoint".to_string(),
            Err(_) => "—".to_string(),
        }
    }
}
