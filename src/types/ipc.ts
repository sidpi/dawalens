/**
 * Mirrors the Serde shapes in `crates/core-matcher/src/models.rs` and
 * `src-tauri/src/commands.rs`. Field names are snake_case exactly as Rust
 * serialises them (no camelCase renaming on the structs).
 */

export type StripExtraction = {
  brand_text: string | null;
  composition_text: string | null;
  quality_issue: string;
  confidence: number;
  is_cut_or_partial: boolean;
  salt_text: string[] | null;
  strengths: string[];
};

export type Medicine = {
  id: number;
  brand_name: string;
  brand_core_alias: string;
  manufacturer: string;
  price_inr: number;
  pack_size: string;
  canonical_salt_key: string;
  raw_composition: string;
  release_type: string;
  dosage_form: string;
  therapeutic_class: string;
  plain_category: string;
  common_use_en: string;
  safety_caution: string | null;
  source_count: number;
  score: number;
};

export type GenericMatch = {
  drug_code: string;
  generic_name: string;
  canonical_salt_key: string;
  release_type: string;
  unit_size: string;
  mrp_inr: number;
  score: number;
};

/** Externally tagged enum: `{ "Verified": { ... } }`. */
export type ResolutionStatus =
  | { RetakeRequired: { tip: string } }
  | { FlipStripRequired: { candidates: Medicine[]; prompt: string } }
  | {
      Verified: { medicine: Medicine | null; generic_alternative: GenericMatch | null };
    }
  | {
      NotInDatabase: {
        extracted_brand: string | null;
        extracted_salts: string[];
        strengths: string[];
      };
    };

export type ScoreDebug = { brand_name: string; score: number };

export type ScanResult = {
  status: ResolutionStatus;
  plain_category: string | null;
  purpose_en: string | null;
  explanation_localized: string | null;
  provider_used: string;
  model_used: string;
  fallback_attempts: number;
  extracted: StripExtraction | null;
  top_scores: ScoreDebug[];
};

/** `search_medicine_manual` returns the 6-field `MedicineSummary`, not `Medicine`. */
export type MedicineSummary = {
  brand_name: string;
  manufacturer: string;
  price_inr: number;
  pack_size: string;
  plain_category: string;
  common_use_en: string;
};

export type DbStats = {
  brands: number;
  aliases: number;
  generics: number;
  version: string;
};

export type DbManifest = {
  schema_version: number;
  version: string;
  download_url: string;
  sha256_zst: string;
  sha256_db: string;
  compressed_bytes: number;
  uncompressed_bytes: number;
  brand_count: number;
  alias_count: number;
  generic_count: number;
  built_at: string;
};

export type DbUpdateInfo = {
  version: string;
  brands: number;
  bytes: number;
};

export type DownloadProgress = {
  stage: string;
  downloaded: number;
  total: number;
  /** One continuous 0–100 scale across downloading → ready. */
  percent: number;
  /** Session id; a new id means a new download run. */
  download_id: number;
  /** Strictly increasing per `download_id`; drop lower values. */
  seq: number;
};

/** `get_db_download_state` — lets a remounted sheet resume the running run. */
export type DbDownloadState = {
  in_progress: boolean;
  download_id: number;
  progress: DownloadProgress | null;
};

/** `check_db_update` — compares the `dawalens-db` manifest with this install. */
export type DbUpdateStatus = {
  update_available: boolean;
  current_version: string;
  latest_version: string;
  brand_count: number;
  compressed_bytes: number;
  is_seed_only: boolean;
  built_at: string;
};

/** `check_app_update` — the matching `.apk` asset of the latest GitHub release. */
export type AppUpdateStatus = {
  update_available: boolean;
  current_version: string;
  latest_version: string;
  release_notes: string;
  apk_name: string | null;
  apk_download_url: string | null;
  apk_size_bytes: number | null;
  sha256_url: string | null;
  release_html_url: string;
};

/** What happened when the APK was handed to Android's package installer. */
export type InstallTriggerResult = {
  status: "installer_launched" | "permission_required" | "open_browser" | string;
  message: string;
  url: string | null;
};

export type AppUpdateProgress = {
  stage: string;
  downloaded_bytes: number;
  total_bytes: number;
  percent: number;
};

export type ProviderId = "gemini" | "opencode_zen";

export type UserSettings = {
  gemini_api_key: string | null;
  opencode_api_key: string | null;
  opencode_base_url: string | null;
  gemini_model: string | null;
  opencode_model: string | null;
  active_provider: string;
  /** `owner/repo` used for the app self-updater. */
  app_repo: string;
  /** `owner/repo` that receives medicine submissions (`dawalens-db`). */
  db_repo: string;
  /** Optional fine-grained GitHub PAT; stored on this phone only. */
  github_pat: string | null;
  target_lang: string;
  font_scale: number;
};

export type SaveSettingsInput = {
  apiKey: string | null;
  opencodeApiKey: string | null;
  opencodeBaseUrl: string | null;
  geminiModel: string | null;
  opencodeModel: string | null;
  activeProvider: ProviderId;
  targetLang: string;
};

/** ------------------------------------------------- medicine submissions */

/** Editable form state for a missing/misread strip (`SubmissionDraft`). */
export type SubmissionDraft = {
  brand_name: string;
  raw_composition: string;
  /** Empty means "derive from the printed text". */
  release_type: string;
  dosage_form: string;
  manufacturer: string | null;
  pack_size: string | null;
  price_inr: number | null;
  plain_category: string;
  common_use_en: string;
  source_note: string;
  original_extraction: unknown | null;
  submitted_at: string | null;
  /** True when the command filled the form from a fresh photo read. */
  vision_assisted: boolean;
};

/** One row as it lands in `dawalens-db/data/submissions/<slug>.json`. */
export type MedicineSubmission = {
  schema_version: number;
  brand_name: string;
  raw_composition: string;
  canonical_salt_key: string;
  release_type: string;
  dosage_form: string;
  manufacturer?: string;
  pack_size?: string;
  price_inr?: number;
  plain_category: string;
  common_use_en: string;
  source_note: string;
  original_extraction?: unknown;
  submitted_at: string;
};

export type SubmissionArtifacts = {
  submission: MedicineSubmission;
  filename: string;
  repo_path: string;
  json_content: string;
  header_row: string;
  csv_row: string;
  text_summary: string;
  github_new_file_url: string;
  /** False when the JSON was too large to embed in the URL. */
  github_url_embedded: boolean;
};

export type ExportedSubmission = {
  file_path: string;
  filename: string;
  json_content: string;
  csv_row: string;
  text_summary: string;
  github_new_file_url: string;
};

export type CreatedPrResult = {
  pr_url: string;
  pr_number: number;
  branch_name: string;
  file_path: string;
};

export type SubmissionSettings = {
  db_repo: string;
  github_pat: string | null;
  saved_count: number;
};

/** Error classes the pipeline can report, matched from `DawaError` Display text. */
export type ScanErrorKind = "auth" | "model" | "rate" | "offline" | "unknown";
