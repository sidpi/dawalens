/**
 * Mirrors the Serde shapes in `crates/core-matcher/src/models.rs` and
 * `src-tauri/src/commands.rs`. Field names are snake_case exactly as Rust
 * serialises them (no camelCase renaming on the structs).
 */

export type Medicine = {
  id: number;
  brand_name: string;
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
    };

export type ScanResult = {
  status: ResolutionStatus;
  plain_category: string | null;
  purpose_en: string | null;
  explanation_localized: string | null;
  provider_used: string;
  model_used: string;
  fallback_attempts: number;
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

export type DbStats = { brands: number; generics: number };

export type ProviderId = "gemini" | "opencode_zen";

export type UserSettings = {
  gemini_api_key: string | null;
  opencode_api_key: string | null;
  opencode_base_url: string | null;
  gemini_model: string | null;
  opencode_model: string | null;
  active_provider: string;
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

/** Error classes the pipeline can report, matched from `DawaError` Display text. */
export type ScanErrorKind = "auth" | "model" | "rate" | "offline" | "unknown";
