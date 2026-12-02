/** Thin typed wrapper over the Tauri IPC commands registered in `lib.rs`. */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import type {
  AppUpdateProgress,
  AppUpdateStatus,
  CreatedPrResult,
  DbDownloadState,
  DbManifest,
  DbStats,
  DbUpdateInfo,
  DbUpdateStatus,
  DownloadProgress,
  ExportedSubmission,
  InstallTriggerResult,
  MedicineSummary,
  SaveSettingsInput,
  ScanErrorKind,
  ScanResult,
  StripExtraction,
  SubmissionArtifacts,
  SubmissionDraft,
  SubmissionSettings,
  UserSettings,
} from "../types/ipc";

export const OPENCODE_DEFAULT_BASE_URL = "https://opencode.ai/zen/v1";

export const GEMINI_MODEL_PRESETS = ["gemini-3.5-flash-lite"];

export const OPENCODE_MODEL_PRESETS = [
  "deepseek-v4.1-flash-free",
  "hy4-flash-free",
  "nemotron-3.5-super-vl-free",
  "mimo-v2.6-flash-free",
];

/** True inside the Tauri webview; false for `vite preview` / a plain browser. */
export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export const DEFAULT_SETTINGS: UserSettings = {
  gemini_api_key: null,
  opencode_api_key: null,
  opencode_base_url: null,
  gemini_model: null,
  opencode_model: null,
  active_provider: "gemini",
  app_repo: "",
  db_repo: "",
  github_pat: null,
  target_lang: "hi",
  font_scale: 1,
};

export async function analyzeStrip(
  imagesBase64: string[],
  targetLang: string
): Promise<ScanResult> {
  if (!isTauri()) {
    throw new Error("Scanning needs the phone app. Use offline search to look up a name.");
  }
  return invoke<ScanResult>("analyze_strip", {
    imagesBase64,
    targetLang,
  });
}

/**
 * Opens the in-app camera. Resolves with a base64 JPEG, or `null` when the
 * user closed the camera without taking a photo. `preferTorch` starts the
 * viewfinder with the torch on (the "Too Dark" coaching action).
 */
export async function capturePhoto(preferTorch = false): Promise<string | null> {
  if (!isTauri()) return null;
  return (await invoke<string | null>("capture_photo", { preferTorch })) ?? null;
}

export async function searchMedicine(query: string): Promise<MedicineSummary[]> {
  if (!isTauri()) return [];
  return invoke<MedicineSummary[]>("search_medicine_manual", { query });
}

export async function getDbStats(): Promise<DbStats | null> {
  if (!isTauri()) return null;
  try {
    return await invoke<DbStats>("get_db_stats");
  } catch {
    return null;
  }
}

export async function getDbManifestUrl(): Promise<string> {
  if (!isTauri()) return "";
  return invoke<string>("get_db_manifest_url");
}

export async function setDbManifestUrl(url: string): Promise<string> {
  if (!isTauri()) return url;
  return invoke<string>("set_db_manifest_url", { url });
}

export async function checkDbUpdates(): Promise<DbManifest | null> {
  if (!isTauri()) return null;
  try {
    return await invoke<DbManifest | null>("check_db_updates");
  } catch {
    return null;
  }
}

export async function downloadFullDb(): Promise<DbUpdateInfo> {
  return invoke<DbUpdateInfo>("download_full_db");
}

export async function ensureDbInstalled(): Promise<DbUpdateInfo | null> {
  if (!isTauri()) return null;
  return invoke<DbUpdateInfo | null>("ensure_db_installed");
}

export async function onDbProgress(
  handler: (progress: DownloadProgress) => void
): Promise<() => void> {
  if (!isTauri()) return () => undefined;
  const unlisten = await listen<DownloadProgress>("db-download-progress", (event) =>
    handler(event.payload)
  );
  return unlisten;
}

/** True while one download owns the lock; carries the last progress snapshot. */
export async function getDbDownloadState(): Promise<DbDownloadState> {
  if (!isTauri()) return { in_progress: false, download_id: 0, progress: null };
  return invoke<DbDownloadState>("get_db_download_state");
}

/** Compares the `dawalens-db` manifest with the database on this phone. */
export async function checkDbUpdate(): Promise<DbUpdateStatus> {
  return invoke<DbUpdateStatus>("check_db_update");
}

/** Downloads, verifies and hot-swaps the full database. */
export async function downloadFullDatabase(): Promise<DbStats> {
  return invoke<DbStats>("download_full_database");
}

export async function checkAppUpdate(): Promise<AppUpdateStatus> {
  if (!isTauri()) throw new Error("App updates need the phone app.");
  return invoke<AppUpdateStatus>("check_app_update");
}

export async function downloadAndInstallAppUpdate(
  downloadUrl: string,
  expectedSha256Url: string | null,
  releaseHtmlUrl: string
): Promise<InstallTriggerResult> {
  return invoke<InstallTriggerResult>("download_and_install_app_update", {
    downloadUrl,
    expectedSha256Url,
    releaseHtmlUrl,
  });
}

/** Re-opens the installer for an APK that is already on disk. */
export async function installDownloadedUpdate(): Promise<InstallTriggerResult> {
  return invoke<InstallTriggerResult>("install_downloaded_update");
}

export async function onAppUpdateProgress(
  handler: (progress: AppUpdateProgress) => void
): Promise<() => void> {
  if (!isTauri()) return () => undefined;
  const unlisten = await listen<AppUpdateProgress>("app-update-progress", (event) =>
    handler(event.payload)
  );
  return unlisten;
}

export async function getAppVersion(): Promise<string> {
  if (!isTauri()) return "";
  return invoke<string>("get_app_version");
}

export async function getAppRepo(): Promise<string> {
  if (!isTauri()) return "";
  return invoke<string>("get_app_repo");
}

export async function setAppRepo(repo: string): Promise<string> {
  if (!isTauri()) return repo;
  return invoke<string>("set_app_repo", { repo });
}

/* ------------------------------------------------- medicine submissions */

/** Pre-fills the submission form from the last scan (no network) or, with
 * photos and no extraction, runs a light transcription pass. */
export async function draftSubmissionFromScan(
  imagesBase64: string[],
  lastExtraction: StripExtraction | null
): Promise<SubmissionDraft> {
  if (!isTauri()) throw new Error("Submissions need the phone app.");
  return invoke<SubmissionDraft>("draft_submission_from_scan", {
    imagesBase64,
    lastExtraction,
  });
}

/** Builds the JSON/CSV/text artifacts without writing anything. */
export async function previewSubmissionArtifacts(
  draft: SubmissionDraft
): Promise<SubmissionArtifacts> {
  return invoke<SubmissionArtifacts>("preview_submission_artifacts", { draft });
}

/** Writes the JSON/TXT/CSV file (and the strip photo) to app storage. */
export async function exportSubmissionFiles(
  draft: SubmissionDraft,
  format: "json" | "txt" | "csv",
  includePhotoBase64: string | null
): Promise<ExportedSubmission> {
  return invoke<ExportedSubmission>("export_submission_files", {
    draft,
    format,
    includePhotoBase64,
  });
}

/** One-tap pull request; needs a fine-grained PAT in Settings. */
export async function createSubmissionPr(draft: SubmissionDraft): Promise<CreatedPrResult> {
  return invoke<CreatedPrResult>("create_submission_pr", { draft });
}

export async function countSavedSubmissions(): Promise<number> {
  if (!isTauri()) return 0;
  try {
    return await invoke<number>("count_saved_submissions");
  } catch {
    return 0;
  }
}

export async function getSubmissionSettings(): Promise<SubmissionSettings> {
  if (!isTauri()) return { db_repo: "", github_pat: null, saved_count: 0 };
  return invoke<SubmissionSettings>("get_submission_settings");
}

export async function setSubmissionSettings(
  dbRepo: string,
  githubPat: string | null
): Promise<SubmissionSettings> {
  return invoke<SubmissionSettings>("set_submission_settings", { dbRepo, githubPat });
}

/** Opens a web page in the phone's browser (never inside the app webview). */
export async function openExternalUrl(url: string): Promise<void> {
  await invoke("open_external_url", { url });
}

export async function loadSettings(): Promise<UserSettings> {
  if (!isTauri()) return DEFAULT_SETTINGS;
  try {
    return await invoke<UserSettings>("load_settings");
  } catch {
    return DEFAULT_SETTINGS;
  }
}

export async function saveSettings(input: SaveSettingsInput): Promise<void> {
  await invoke("save_settings", {
    apiKey: input.apiKey,
    opencodeApiKey: input.opencodeApiKey,
    opencodeBaseUrl: input.opencodeBaseUrl,
    geminiModel: input.geminiModel,
    opencodeModel: input.opencodeModel,
    activeProvider: input.activeProvider,
    targetLang: input.targetLang,
  });
}

/**
 * Haptics are a nicety: every failure (desktop, no motor, missing plugin) is
 * swallowed so a scan never breaks because of feedback vibrators.
 */
export async function haptic(kind: "light" | "success" | "warning"): Promise<void> {
  if (!isTauri()) return;
  const duration = kind === "success" ? 60 : kind === "light" ? 20 : 220;
  try {
    await invoke("plugin:haptics|vibrate", { duration });
  } catch {
    /* ignore */
  }
}

/** Maps `DawaError` text from the Rust pipeline onto an actionable UI state. */
export function classifyScanError(message: string): ScanErrorKind {
  const text = message.toLowerCase();
  if (text.includes("no vision provider configured") || text.includes("missing api key")) {
    return "auth";
  }
  if (text.includes("rejected credentials") || text.includes("401") || text.includes("403")) {
    return "auth";
  }
  if (text.includes("rate limited") || text.includes("429")) return "rate";
  if (
    text.includes("network error") ||
    text.includes("error sending request") ||
    text.includes("dns") ||
    text.includes("connection")
  ) {
    return "offline";
  }
  if (text.includes("parse error") || text.includes("cannot read") || text.includes("exhausted")) {
    return "model";
  }
  return "unknown";
}

/** Provider has no usable key stored; the gear shows its amber dot. */
export function providerNeedsKey(settings: UserSettings): boolean {
  return settings.active_provider === "opencode_zen"
    ? !settings.opencode_api_key
    : !settings.gemini_api_key;
}
