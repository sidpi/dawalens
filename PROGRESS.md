# DawaLens — Phase progress

## What has been done so far

### Phase 1 + 1.5 + 1.6: core matcher + database builder (`crates/`)
- Cargo workspace at repo root (`resolver = "2"`) with `crates/core-matcher`, `crates/db-builder`, `crates/eval-runner`, and `src-tauri`.
- `core-matcher`: `StripExtraction`, `ScanResult`, `ResolutionStatus`, `GenericMatch`, `Medicine`; canonical salt normalizer (noise-token stripping, salt aliasing, strength normalization, sorted multi-salt keys, strict `release_type` separation); deterministic resolver.
- SQLite schema + **FTS5 trigram** `brands_fts` (external content, `detail='none'`); weighted scoring (0.55 brand + 0.35 salt + 0.10 strength/release); LASA safety gates (`RetakeRequired`, `FlipStripRequired`, short-only-fragment guardrail); back-side-only fallback; strict salt+release Janaushadhi join (`SR` never matches `IR`).
- `db-builder` CLI ingests brand CSV + Janaushadhi CSV → `data/medicines.db` (50 brands + 42 generics); `data/sample_50_indian_medicines.csv`, `data/sample_janaushadhi.csv`.
- `cargo test --workspace` passes; 250k-row `#[ignore]` benchmark exists.

### Phase 2 + 2B: Gemini 3.5 Flash-Lite + OpenCode Zen vision
- `image_prep`: JPEG/PNG decode, longest edge → 1400px, JPEG q85, base64 + `data_url()`.
- `providers`: `VisionProvider` trait, `ProviderKind`, `ModelTarget`, serializable `RouterConfig`, `gemini_first`, `opencode_first`, `from_env`, shared medical prompt, `RateLimited`, `AuthFailed`, `NoProviderConfigured`, `ProviderExhausted`.
- Gemini provider: `gemini-3.5-flash-lite`, `x-goog-api-key`, `thinkingLevel LOW/MINIMAL`, `MEDIA_RESOLUTION_HIGH`, JSON `responseSchema`, no forbidden fields.
- OpenCode Zen provider: `https://opencode.ai/zen/v1`, `Authorization: Bearer`, `deepseek-v4.1-flash-free` → `hy4-flash-free` → `nemotron-3.5-super-vl-free` → `mimo-v2.6-flash-free`, `response_format: json_object`, defensive JSON parse, `image_url` high detail; text-only/alpha models excluded.
- `ProviderRouter` failover across `429`/`404`/`5xx`/network/parse, skips missing keys.
- `analyze_strip_photos(...)`; translation only on verified SQLite `plain_category` + `common_use_en`; skip translation when `target_lang == "en"`.
- `ScanResult` adds `provider_used`, `model_used`, `fallback_attempts`, `explanation_localized`.

### Phase 3: Tauri v2 mobile host (`src-tauri/`)
- Tauri v2 (`dawalens`, lib `dawalens_lib`, `mobile_entry_point`), `com.dawalens.stripreader`.
- `AppState { Mutex<Connection>, reqwest::Client, db_path }`.
- `db_bootstrap`: seeds the bundled DB into `app_data_dir`, version-gated replace via temp-file rename, `db_version.txt`; unit tests for fresh copy / upgrade / no-op.
- IPC: `analyze_strip`, `search_medicine_manual`, `get_db_stats`, `save_settings`, `load_settings`; heavy work off UI thread (`spawn_blocking` + async handle); base64 decode; API key from `tauri-plugin-store` with `GEMINI_API_KEY` dev fallback.
- Plugins: `tauri-plugin-store`, `tauri-plugin-haptics` driven from the webview via `@tauri-apps/api` `invoke` (`plugin:haptics|vibrate`).
- Camera is **not** a Rust plugin (see "Camera capture" below).
- `tauri.conf.json`: identifier `com.dawalens.stripreader`, `icons/icon.ico`, portrait. `bundle.resources` removed — the seed DB is embedded with `include_bytes!`.
- `src-tauri/mobile-permissions/` keeps the manifest template (CAMERA, VIBRATE, optional autofocus/flash, portrait); merged into the generated AndroidManifest.
- `cargo test --workspace` passes; no OpenSSL.

### Phase 4: elderly-first UI (`src/`)
- **IPC layer** (mandated Step 0): `src/types/ipc.ts` mirrors the Rust Serde shapes exactly — snake_case fields, externally tagged `ResolutionStatus` (`{ "Verified": … }`), and `MedicineSummary` (6 fields) for `search_medicine_manual`, which is *not* `Medicine`.
- `src/lib/tauriApi.ts`: typed wrappers (`analyzeStrip`, `searchMedicine`, `getDbStats`, `loadSettings`, `saveSettings`, `haptic`), browser-safe fallbacks via `isTauri()`, `classifyScanError` mapping `DawaError` text to `auth | model | rate | offline | unknown`, `providerNeedsKey` for the gear's amber dot, and the model-preset lists.
- `tsconfig.json` (strict, `noUnusedLocals`) so `npx tsc --noEmit` runs; `npm run build` is still plain `vite build`.
- `src/App.tsx` + `src/styles.css`: 19px base type, 26px+ banner, 52–76px tap targets, `env(safe-area-inset-*)` padding, max 460px column.
- Screens: camera Home (language pill, gear + amber `dot` when the active provider has no key, 16:9 framing guide, 76px capture, gallery + offline search), scanning overlay with Cancel, Verified Result, safety Gate, Offline Search, Settings bottom sheet.
- Result screen: colour-coded category banner (sugar / bp / acidity / pain / infection tones), **Read Aloud** via `speechSynthesis` with BCP-47 locales plus an inline "no voice installed" fallback, brand card or *Identified by salt — brand cut off* badge, release-type pill (SR/ER/XR/CR/DT/MD), localized use, Janaushadhi card with MRP vs MRP and `Save ₹X per strip — N% cheaper`, persistent safety footer, sticky *Scan Another Strip*.
- Gate screen covers `FlipStripRequired` (photo thumbnail + candidates + *Take Back-Side Photo*, which re-invokes `analyze_strip` with `[front, back]`), `RetakeRequired` (Rust tip + retake), and provider errors with actionable buttons: auth → Open Settings, rate → Retry / Switch Provider, offline → Offline Search, model → Open Settings.
- Settings bottom sheet: Gemini | OpenCode segmented switcher, per-provider API key (masked + Show), per-provider model chips **and** free-text model ID, collapsible OpenCode Base URL, Save, offline DB counts + search launch.
- Haptics: light on shutter, 60ms verified, 220ms flip/retake/error, all wrapped so desktop/browser never crashes.

#### Backend additions for the sheet (additive only)
- `UserSettings` gained `opencode_api_key`, `opencode_base_url`, `gemini_model`, `opencode_model`, `active_provider`; `save_settings` accepts all of them and `load_settings` returns them.
- `commands::router_config` applies stored values over `from_env`, picks `gemini_first`/`opencode_first` from `active_provider`, and prepends a custom model as a `ModelTarget`. Core matching logic untouched.
- `ModelTarget` re-exported from `core-matcher`.
- No `test_provider_connection` command exists, so the Test Connection UI is omitted rather than faked.

#### Verified at 390×844 (browser preview)
- Home, Offline Search, and both Settings tabs (Gemini and OpenCode incl. the Advanced Base URL disclosure) render correctly; viewport measures a true 390 CSS px.
- Verified Result and Gate screens are **not** visually verified — they need a real scan through the Tauri IPC, which the browser preview does not provide.

### Camera capture — system camera, not the third-party plugin
`tauri-plugin-camera` was removed (Cargo dep, `lib.rs` init, and `capabilities/mobile.json`). Reasons:

- Its `CameraActivity` builds buttons in **raw pixels** (`FrameLayout.LayoutParams(140, 140)`, `marginStart = 48`) anchored with `Gravity.BOTTOM` while hiding the system bars. On the test phone (1080×2340, 450 dpi) the shutter row sat under the gesture area and the post-capture "OK" fell off-screen — exactly the reported bug.
- It pulled `androidx.camera:camera-core:1.2.2`, which ships `libimage_processing_util_jni.so` with **4 KB** LOAD alignment (`0x1000`), i.e. genuinely not 16 KB compatible. Bumping that would have meant vendoring the plugin's Gradle files.

Interim replacement (superseded): a hidden `<input type="file" accept="image/*" capture="environment">` in `App.tsx`, which launched the **system** camera app. It respected insets but broke the flow out of the app, which is why it was replaced.

### Camera capture — in-app CameraX (`strip-camera`)

Capture now happens inside DawaLens, with a live preview and a torch toggle.

- **Kotlin activity** `gen/android/app/src/main/java/com/dawalens/stripreader/CameraCaptureActivity.kt`: full-screen `PreviewView` (`LifecycleCameraController`, `IMAGE_CAPTURE`), dashed strip guide, `Close`, `Take photo` (76 dp) and a `Torch off/on` pill. Every control is sized in **dp** and padded from `systemBars() or displayCutout()` insets, so nothing hides under the gesture bar or notch — the original defect. The torch pill is only shown when `CameraInfo.hasFlashUnit()` is true and is driven by the `torchState` LiveData, so its label always matches the real hardware state.
- **Kotlin plugin** `StripCameraPlugin.kt`: `@Command capture` → `startActivityForResult` → `@ActivityCallback onCaptured`, resolving `{ path }` on success, `{ reason }` on failure and `{}` on cancel.
- **Rust bridge** `src-tauri/src/camera.rs`: a `strip-camera` `TauriPlugin` registering the Android class `com.dawalens.stripreader.StripCameraPlugin` via `api.register_android_plugin`, plus the `capture_photo` command. It runs `run_mobile_plugin` on `spawn_blocking`, reads the cached JPEG, deletes it and returns base64 — so the frontend keeps using the same `analyze_strip` path as gallery photos.
- **Frontend** `src/App.tsx` + `src/lib/tauriApi.ts`: `capturePhoto()` (`invoke("capture_photo")`, `null` when the camera was closed) feeds the existing `analyze` flow, including the front/back flip merge. The `<input capture>` for the camera is gone; the gallery input stays.
- **Gradle** `app/build.gradle.kts`: `androidx.camera:camera-core|camera-camera2|camera-lifecycle|camera-view:1.5.2`. Version 1.5.2's `libimage_processing_util_jni.so` / `libsurface_util_jni.so` are **16 KB aligned (`0x4000`)** — verified with `llvm-readelf` before adopting, so the old 16 KB dialog cannot come back.
- Manifest gains `CameraCaptureActivity` (`exported=false`, portrait, `Theme.dawalens.Camera` = black window, no action bar); `CAMERA` runtime permission is requested by the activity itself.

## Phase 5: Round 1 evaluation harness (`crates/eval-runner`)

- `clap` CLI: `--images`, `--ground-truth`, `--db` (default `src-tauri/resources/medicines.db`), `--provider gemini|opencode|custom`, `--model`, `--base-url`, `--api-key-env`, `--rpm` (default 10), `--out`.
- Reuses `core_matcher::pipeline::analyze_strip_photos` + `ProviderRouter`; **no** duplicated HTTP logic. A single `ModelTarget` goes into `route_order`, so a run never silently fails over to a second provider and the accuracy numbers stay attributable.
- `--provider custom` is the existing OpenAI-compatible OpenCode client with a user-supplied `--base-url` and `--model` (core-matcher has no third provider kind; adding one would duplicate the client).
- Rate cap spaces calls at `60/rpm` seconds; `RateLimited` errors back off `max(2^(n+1), retry_after)` up to 3 retries before being recorded as an error.
- Report: provider/model/base URL/db path/timestamp header, Overall + per-`photo_type` summary (Top-1 brand, salt+release, safe abstention, dangerous wrong-drug, provider errors, avg & P95 latency), and a failure audit listing every dangerous case and every provider error.
- `data/eval_ground_truth.example.csv`: 13 rows across all four photo types incl. LASA pairs (Telma 40 / Telma-H, Glycomet 500 SR / Glycomet-GP 2).
- `README.md`: architecture, db rebuild, provider keys, Android (targets, env vars, manifest permissions, dev + APK) and iOS (`NSCameraUsageDescription`), benchmark commands.
- Checks: `cargo test --workspace` (27 + 5 + 5 tests pass), `cargo build -p eval-runner`, `cargo check --workspace`, `npm run build` all exit 0; `cargo tree | grep -i openssl` empty.

## Android build + install (verified)

- Phone `RZCY91DT9QF` (SM-M366B): physical 1080×2340, density 450, **override density 420**. Layout is all CSS px, so the UI is density-independent; the removed native camera was the only pixel-positioned UI.
- Release build: `npx tauri android build --apk --target aarch64` → `src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk` (**20 MB**, was 1.1 GB for the universal debug build).
- Signing: `gen/android/app/build.gradle.kts` has a `localRelease` signing config pointing at `~/.android/debug.keystore`, wired into the release build type, so no extra secrets are needed for local test installs. Replace with a real keystore before distributing.
- Manifest verified: `android:debuggable` **absent** (non-debuggable) and `extractNativeLibs=false`.
- 16 KB page size: only `lib/arm64-v8a/libdawalens_lib.so` is packaged; `llvm-readelf -l` shows all LOAD segments at align `0x4000`; `zipalign -c -P 16 -v 4` reports `OK` (offset 704512). The "not 16 KB-compatible" dialog should no longer appear, and the non-debuggable note no longer applies.
- Installed with `adb install -r`; launches cold and stays up (PID alive, no `FATAL`/`AndroidRuntime`/Rust panic); `CAMERA` + `VIBRATE` granted; seeded DB present at `/data/user/0/com.dawalens.stripreader/medicines.db`.
- `cargo test -p dawalens` passes (5 tests).

## Resolved earlier: Vite EBUSY crash

`server.watch.ignored` (`**/node_modules/**`, `**/target/**`, `**/src-tauri/gen/**`, `**/jniLibs/**`) in `vite.config.ts` fixed the watch race on the copied `.so`.

## Resolved earlier: setup hook panic on Android

Symptom: `SIGABRT` ~3s after launch, `RustStdoutStderr`: `Failed to setup app: error encountered during setup hook: No such file or directory (os error 2)`.

Cause: `BaseDirectory::Resource` is not a readable filesystem path on Android (resources live inside the APK as `assets/resources/...`).

Fix: seed DB embedded via `include_bytes!`/`include_str!` and written out by `bootstrap_from_bytes`.

## Blocked: LAN dev server for `tauri android dev`

On this machine any listener that asks for `0.0.0.0` binds `127.0.0.1` only — reproduced with Vite (`--host 0.0.0.0`) and a plain Node `http.listen(1422, "0.0.0.0")`. The CLI therefore stalls at `Waiting for your frontend dev server to start on http://192.168.1.19:1420/`. Environmental, not a DawaLens bug.

Use the APK flow above for on-device runs. `adb reverse tcp:1420 tcp:1420` is the untried option for restoring hot reload.

### Phase 6: full 253k Kaggle ingestion (`crates/db-builder`, resolver, bootstrap)
- Data reality first: `data/raw/` was empty, so both public exports were pulled unauthenticated from
  Kaggle's API. The *healtcare-dataset* (248,218 rows) has **no** composition/price/pack/manufacturer —
  it only carries `use0..use4`, `Therapeutic Class`, substitutes and side effects. The spec's columns
  (`short_composition1/2`, `price(₹)`, `Is_discontinued`, `pack_size_label`, `type`) belong to the
  A-Z export (253,973 rows). The builder ingests the A-Z file as brands and joins uses by
  `normalize_brand(name)`.
- `db-builder` rewritten into `columns.rs` (BOM/punctuation-proof header auto-detection across all
  three layouts), `clean.rs` (price `₹`/`Rs.`/commas/`NA` → `NULL`, dosage form from pack label,
  160-char `common_use_en`), `classify.rs` (fixed salt-keyword badge table → use text → therapeutic
  class → `General Medicine`, zero LLM calls), `ingest.rs` (single-pass streaming, dedupe on
  `(brand, salt, release, pack)` preferring available+priced, one transaction, FTS rebuild, `VACUUM`).
- Result: 253,973 read → 252,660 inserted (1,313 duplicates), 225,910 enriched, 7,876 discontinued
  kept, 119.4 MB DB, 25.2 MB `.zst`, 16 s build (release), coverage Antibiotic 30.7% / Fever-Pain
  16.6% / General 16.2% / Acidity 10.4% / Allergy 9.1% / BP 5.2% / Sugar 4.9% / rest <3%.
- **Bug found and fixed**: `brands_fts` used `detail='none'`, and the trigram tokenizer rewrites any
  4+ char query term into a phrase, which `detail='none'` rejects — so every real FTS query had been
  failing silently and recall fell back to a `LIKE` scan (and `search_medicine_manual` errored). FTS
  now uses the default detail; bm25 ordering was measured at 30–114 ms over composition words, so
  ranking is done in Rust over a capped 150-candidate pool with per-token probes (<1 ms).
- Retrieval is now two-stage: exact brand → prefix range scan → exact salt+release index → capped
  trigram probes (brand tokens first, form words filtered) → weighted Rust scoring and safety gates.
- Scoring fixes forced by real 253k rows: containment scaled by nearest-prefix tightness so `Pan-D`
  beats `Astrapan-D` and `dolo 650` beats `Aeldolo 650mg`; brand comparison strips form/release words
  (`Capsule PR`, `Tablet`) so a printed `Pan-D` matches `Pan-D Capsule PR`; release is read from
  brand+composition together (`Glycomet 500 SR` prints the marker on the brand); an unprinted marker
  scores 0.35 instead of vetoing, while an explicit mismatch still scores 0; the LASA gate compares
  against the best *different-salt* candidate using a relative gap.
- `core-matcher/tests/mobile_db.rs`: 7 real-data tests (gate strips, SR, LASA flip, back-side-only,
  trigram recall at 253k, latency). Release timings 0.93–1.47 ms.
- Mobile bundle: `db_bootstrap` streams the embedded `.zst` via pure-Rust `ruzstd` into
  `medicines.db.tmp` then renames; version comparison is now exact text (`v3-kaggle-253k`) instead of
  numeric-only, which would never have replaced the old 50-row DB. `build.rs` embeds `.zst` when
  present and the raw 119 MB DB otherwise.
- `data/raw/` is gitignored (hundreds of MB of downloads).

## Phase 7: resolver hardening, vision fixes and the release DB downloader (`ad63285`)
- Resolver tuned against real 253k rows: two-stage retrieval (exact brand → prefix range → exact
  salt+release → capped per-token trigram probes), brand-core comparison that strips form/release
  words, prefix-weighted containment, a soft release score when the marker is not printed, and a
  LASA gate comparing the best *different-salt* candidate with a relative gap.
- Target indexes added: `idx_brands_name_norm`, `idx_brands_salt_release`, `idx_generics_salt_release`.
- Vision hardening in `providers/` (prompt + JSON guard + retry behaviour) and per-phrase tokenised
  FTS queries in `search_medicine_manual`.
- **The seed is gone.** `src-tauri/src/db_updater.rs` downloads the database from the `dawalens-db`
  GitHub Release: `manifest.json` (`schema_version`, `version`, `download_url`, `sha256_zst`,
  `sha256_db`, `brand_count`, `alias_count`, `generic_count`, `compressed_bytes`, `built_at`),
  streamed download with `db-download-progress` events, both SHA-256 digests verified, `ruzstd`
  decompression, `SELECT COUNT(*) FROM brands` sanity check, atomic rename, live `Connection` swap.
- First launch (`ensure_db_installed`) uses the same downloader, so `src-tauri/resources/` is now
  empty and `build.rs` is a plain `tauri_build::build()`.
- The manifest URL is stored in `tauri-plugin-store` (`db_manifest_url`) with a placeholder
  auto-migration to `https://github.com/sidpi/dawalens-db/releases/download/db-latest/manifest.json`;
  `DAWALENS_DB_MANIFEST_URL` overrides the default at compile time.

## Phase 8: in-app updates — database and APK (`84deb2a`)
- **Settings → Updates** adds two independent cards; the camera and result screens are unchanged.
- Database card: `check_db_update` (manifest version vs the phone's `db_version.txt`, plus a
  seed-only check) and `download_full_database`, with the progress bar reading
  Downloading → Verifying → Installing → Updated.
- App card: `check_app_update` reads
  `https://api.github.com/repos/{owner}/{repo}/releases/latest` with a DawaLens user agent, strips a
  leading `v`, compares with `semver`, and picks the APK asset matching the device ABI
  (`aarch64`/`arm64`, `armeabi`/`armv7`, else `universal`) plus an optional `SHA256SUMS.txt`.
  GitHub 403/429 is reported as a rate-limit message instead of a raw HTTP error.
- `download_and_install_app_update` guards concurrency with an `AtomicBool`, refuses non-`https`
  URLs, streams to `cache/updates/dawalens-update.apk.part`, hashes per chunk, throttles
  `app-update-progress` to ~150 ms, matches the checksum against the **release asset name** (the
  name in `SHA256SUMS.txt`, not the local filename), renames, and opens the installer.
- `crates/tauri-plugin-apk-installer`: Android bridge built on the same pattern as `strip-camera`
  (`register_android_plugin` + `run_mobile_plugin` on `spawn_blocking`), no Gradle module, no-op
  stubs on desktop. Kotlin `ApkInstallerPlugin.kt` uses `parseArgs(InstallApkArgs)`, checks
  `canRequestPackageInstalls()`, opens `ACTION_MANAGE_UNKNOWN_APP_SOURCES` when the grant is missing,
  and otherwise fires `ACTION_VIEW` on a `FileProvider` content URI (`${applicationId}.fileprovider`,
  `res/xml/file_paths.xml` → `cache-path updates/`). Manifest gains `REQUEST_INSTALL_PACKAGES`.
- `install_downloaded_update` re-opens the installer for the APK already in the cache, so granting
  "install unknown apps" does not trigger a second download.
- `get_app_version`, `get_app_repo` / `set_app_repo` back the card's installed-version line and the
  **Advanced: update sources** fields (manifest URL + `owner/repo`, Reset to Defaults).
- Frontend: `DbUpdateStatus`, `AppUpdateStatus`, `InstallTriggerResult`, `AppUpdateProgress` typed in
  `src/types/ipc.ts`; `checkDbUpdate`, `downloadFullDatabase`, `checkAppUpdate`,
  `downloadAndInstallAppUpdate`, `installDownloadedUpdate`, `onAppUpdateProgress`, `getAppVersion`,
  `getAppRepo`, `setAppRepo` in `src/lib/tauriApi.ts`; badges, progress bars and release-notes
  styling in `src/styles.css`.
- `README.md` gained §1.1 (repository & build structure), the `REQUEST_INSTALL_PACKAGES` /
  FileProvider notes and §4.3.1 (in-app updates).
- Build notes: the release APK no longer carries a seed (21.7 MB, `zipalign -c -P 16` OK); the local
  `~/.android/debug.keystore` had to be regenerated because `validateSigningUniversalRelease` failed
  without it. Kotlin `Invoke` has no `getString` in Tauri v2 — `parseArgs` is the API.

## Phase 9: missing/misread strip submissions
- **No random medicine.** The resolver's guards were re-read, not relaxed: the hard floor is still
  `score >= 0.65`, short brand cores still need exact/prefix/near aliases, and a candidate with
  **zero** active-ingredient overlap is dropped before scoring. The fallback to a strict
  salt+release join can only return a composition match, otherwise `NotInDatabase`.
- `core_matcher::submission` (new) is pure and deterministic: `MedicineSubmission` (`schema_version`
  1), `SubmissionDraft`, `build_submission_artifacts` → `{filename, repo_path, json_content,
  header_row, csv_row, text_summary, github_new_file_url, github_url_embedded}`. The salt key comes
  from `normalizer::canonical_salt`, the release from `release_type` unless the form overrides it,
  optional text is trimmed/omitted, CSV fields quote commas/quotes/newlines, RFC3339 timestamps are
  computed without a date crate, and the GitHub URL percent-encodes the body and drops the
  `value=` parameter above 7000 characters.
- `src-tauri/src/submissions.rs` (new): `draft_submission_from_scan` (reuses the last
  `StripExtraction`, or runs the configured vision provider over the photo for visible text only),
  `preview_submission_artifacts`, `export_submission_files` (JSON/TXT/CSV under
  `app_data/submissions/`, optional local JPEG of the strip), `create_submission_pr` (default branch
  → base sha → branch `submission/<slug>` → `PUT contents/data/submissions/<slug>.json` → PR, with
  `Accept: application/vnd.github+json`, `X-GitHub-Api-Version: 2022-11-28`,
  `User-Agent: DawaLens-Mobile/1.0`), `open_external_url`, and submission settings/saved-count.
- Token safety: no PAT anywhere in the tree; it is read/written only through `tauri-plugin-store`
  (`github_pat`, `db_repo`). `create_submission_pr` returns the typed
  "No GitHub token configured — use Export File or Open in GitHub Browser instead" error and a unit
  test asserts it never panics.
- `tauri-plugin-opener` added (cached crate, rustls only) purely so a Rust command opens the GitHub
  Web URL in the phone's browser; `reqwest` stays on `rustls-tls`, `cargo tree -p dawalens | grep -i
  openssl` is still empty.
- UI: `src/components/SubmitMedicineSheet.tsx` (photo thumbnail, editable brand/salt, release and
  category selectors, plain-language use, collapsible manufacturer/pack/price, debounced JSON|CSV
  preview, saved-file card, PR card) plus entry points on `NotInDatabase` ("Submit Missing
  Medicine"), `RetakeRequired` ("Not in database? Submit this strip"), `FlipStripRequired` ("Submit
  this strip as missing") and the muted "Wrong medicine? Submit correction" footer on Verified.
  Settings → **Advanced: medicine submissions** holds the repo, the masked PAT with Show/Hide and
  the saved-file counter.
- Tests added: `test_submission_generates_valid_json_and_csv`, `test_github_new_file_url_encoding`,
  `oversized_payload_drops_the_embedded_value`, `missing_brand_or_salt_is_a_clean_error`,
  `release_marker_is_derived_when_not_selected`, `timestamps_are_rfc3339_utc`,
  `test_pr_requires_token_clean_error`, `repo_placeholders_and_junk_fall_back_to_the_default`.
  `test_unlisted_sumo_never_matches_amoxil` still passes unchanged.
- Verified: `cargo check --workspace`, `cargo test --workspace` (38 + 7 + 13 + 13 + 5 + … passed,
  including the new submission tests and the unchanged `test_unlisted_sumo_never_matches_amoxil`),
  `npx tsc --noEmit`, `npm run build`, empty `cargo tree -p dawalens | grep -i openssl`, and a
  full `npx tauri android build --apk --target aarch64` (22.4 MB universal APK, `zipalign -c -P 16`
  "Verification successful") — so `tauri-plugin-opener` cross-compiles for Android.
- Release: app version bumped to **0.1.1** (`tauri.conf.json`, `src-tauri/Cargo.toml`,
  `package.json`; APK `versionName=0.1.1`, `versionCode=1001`), and the APK from this tree is
  published as https://github.com/sidpi/dawalens/releases/tag/v0.1.1 with
  `dawalens-arm64-v8a.apk` (22.4 MB) and `SHA256SUMS.txt`
  (`1e352d29c3fb724c75936746e5f6c325e46fb8df259e09e4c55b5b5ff45ebc51`).
  `https://api.github.com/repos/sidpi/dawalens/releases/latest` now returns `v0.1.1` with both
  assets, so **Settings → Updates → Check for App Update** finds an ABI-matched asset from an
  installed 0.1.0 build.
- Docs: README §1.1 rows and a new §4.3.2.

## Phase 10: release workflow + single-flight DB download (0.1.2)
- **Root cause of the jumping progress confirmed**: `src/main.tsx` renders `<App />` inside
  `React.StrictMode`, so the mount effect ran `ensure_db_installed` twice; both calls entered
  `db_updater::download_and_install`, each wrote the same `medicines.db.zst.tmp`, and each emitted
  its own `db-download-progress` stream — three climbing percentages, one channel. Nothing
  serialised the runs, and the Settings sheet kept its own listener on top.
- `download_guard.rs` (new): `DownloadGuard::try_acquire(&AtomicBool)` with `Drop`, returning
  `DOWNLOAD_ALREADY_IN_PROGRESS` to the loser. `download_and_install` — which backs both
  `ensure_db_installed` (first launch) and `download_full_database` — takes it before any network
  call, so StrictMode, a double tap or an overlapping first-launch download cannot multiply.
  `app_updater::download_and_install_app_update` uses the same guard instead of a hand-reset
  `compare_exchange`.
- `AppState` gained `db_download_in_progress: Arc<AtomicBool>`, `active_download_id: AtomicU64` and
  `db_download_progress: Mutex<Option<DownloadProgress>>`; `get_db_download_state` returns the
  snapshot so a remounted Settings sheet resumes the run it can see.
- Each run writes `medicines-<download_id>.db.zst.part` and `.db.part`; `clean_stale_parts` deletes
  leftover `medicines-*.part` plus the legacy `.tmp` files at startup.
- `ProgressTracker` maps every stage onto one continuous scale (downloading 0–75, verifying 78,
  extracting 80–96, swapping 98, ready 100), throttles to 180 ms, always emits on stage change and
  completion, keeps `percent` non-decreasing and `seq` strictly increasing. `DownloadProgress`
  carries `download_id` + `seq`.
- Frontend: download state and the single `db-download-progress` listener live in `App`; the sheet
  only renders them. `startDbDownload` holds a synchronous `useRef` lock, treats
  `DOWNLOAD_ALREADY_IN_PROGRESS` as "already running" rather than an error, and the card shows
  "No database installed yet" or the real brand count instead of a permanent "Loading…" while a
  download runs. Out-of-order events (same `download_id`, `seq <= last`) are dropped and percent is
  clamped per run.
- **CI release**: `.github/workflows/release.yml` builds the aarch64 APK on a `v*` tag (fresh
  `tauri android init`, then the tracked `gen/android` customisations restored over it), fails on a
  tag/config version mismatch, verifies with `zipalign -c -P 16` + `aapt2 dump badging`, and
  attaches `dawalens-arm64-v8a.apk` + `SHA256SUMS.txt` to the release. App version bumped to 0.1.2.
- Tests: `download_guard::three_concurrent_callers_acquire_exactly_once` (one winner, two
  rejected, slot free after drop), `progress_seq_increases_and_percent_never_drops` over all five
  stages, `stage_transitions_emit_even_within_the_throttle_window`,
  `downloading_cannot_reach_the_verifying_band`.
- **CI verified end to end.** Run `46929158031` on the `v0.1.2` tag finished green in 6m54s on
  `ubuntu-latest`: fresh `tauri android init` + restore -> APK build -> `zipalign -c -P 16`
  "Verification successful" -> `package: … versionCode='1002' versionName='0.1.2'` -> assets
  attached to https://github.com/sidpi/dawalens/releases/tag/v0.1.2
  (`dawalens-arm64-v8a.apk` 22,457,474 bytes, `SHA256SUMS.txt`, digest
  `9a52497c91fa7fa66c962efbe3895a571126c13a60307a79cbf896f586e6d860`), and
  `releases/latest` now returns `v0.1.2`. Fixes found by running it: `android-actions/setup-android@v3`
  fails on the removed `tools` package, so the workflow drives the preinstalled `sdkmanager` directly
  and installs `platforms;android-37.0` (the 37 SDK package is named `37.0`).

## Phase 11: hand-written release notes (`aa7bd52`)
- Problem: the `v0.1.2` release body was only GitHub's generated `**Full Changelog**` line,
  because `generate_release_notes` lists pull requests and this repo commits straight to `main`.
  The hand-written 0.1.1 body was the format wanted.
- `release-notes/v<version>.md` (new directory) now holds the notes per release; the v0.1.2 file
  documents the single-flight DB download fix, the monotonic progress bar, the "No database
  installed yet" card and the CI-built APK.
- `.github/workflows/release.yml`: checkout uses `fetch-depth: 0` (tags and history), a
  **Compose the release notes** step copies `release-notes/$GITHUB_REF_NAME.md` to
  `$RUNNER_TEMP/release-notes.md`, or — when the tag has no file — writes a header plus
  `git log` of the commits since the previous tag, then appends the `Full Changelog` compare
  link (`git describe --tags --abbrev=0 "<tag>^"`), and exposes it as `body_path`.
  `softprops/action-gh-release` now uses `body_path` instead of `generate_release_notes`.
- Verified locally: the workflow still parses as YAML and the compose script, run against the
  real repo with `v0.1.2`, resolved `PREV=v0.1.1` and produced the curated body plus
  `.../compare/v0.1.1...v0.1.2`.
- Existing release fixed in place: `gh release edit v0.1.2 --notes-file` replaced the bare
  changelog line with the curated notes (same body the next tag will publish).
- README §1.1 (new `release-notes/` row, workflow row) and §4.6 (step 5 + "two things per
  release") updated.
- Not yet exercised: the notes step inside Actions itself (no tag pushed since the change); the
  next `v*` tag is the first real run.

## Phase 12: photo robustness, Not Sure gate and accuracy report (`275ea84`)

Roadmap heading was "Phase 6"; the repo's numbering had already reached 11.

- **On-device quality gate** (`crates/core-matcher/src/image_quality.rs`). Centre ROI (inner
  70% width x 50% height, matching the guide box) gives `mean_luma`, `dark_pixel_ratio` (luma
  < 35), `glare_pixel_ratio` (luma > 245), Laplacian-variance `sharpness_score` on a 480px
  copy, plus the largest contiguous blown-out blob. `QualityThresholds` holds every limit
  (`32` / `0.65` / `0.22` / `45`, specular blob `0.10`). Hard rejects (`TooDark`,
  `HeavyGlare`, `BlurryOrTooFar`) never reach a provider; dim (32–85 luma) or flat (2nd–98th
  percentile spread < 60) photos get gamma 0.65 → percentile stretch → 3x3 unsharp mask, then
  the existing EXIF-upright 1600px JPEG encoder. `image_prep` was split into `decode_upright`
  + `encode_image` so the gate inspects exactly what is uploaded.
- **Zero-guess resolution.** `NotSureReason` (tagged `reason`: `too_dark`, `heavy_glare`,
  `blurry_or_too_far`, `torn_strip_ambiguous`, `conflicting_photos`, `low_confidence`,
  `not_in_database`) and `ResolutionStatus::NotSure(NotSureInfo)` with `headline_en`,
  `coaching_tip_en`, localized copy, `recommended_action` and `can_append_photo`. Offline copy
  for English + Hindi/Tamil/Telugu/Marathi/Bengali/Kannada lives in `guidance.rs`, so a local
  rejection answers without a translation call. `NotInDatabase` now returns
  `NotSure(NotInDatabase)`, keeping the extracted brand/salts for the submission form.
- **Multi-photo fusion.** The pipeline reads each photo separately (up to 3) and the resolver
  merges at max readable confidence, dedupes brand/salt/strength text, and joins multi-salt
  compositions with ` + ` — the old space join created `nimesulide100mgparacetamol325mg` and
  zeroed the salt score. Photos whose ingredient sets are disjoint return
  `ConflictingPhotos`. Cut strips with no printed salt and several compositions within 0.18
  score return `TornStripAmbiguous`; a readable salt side resolves
  `identified_by_salt_only: true`. Floors: 0.68 with salt evidence, 0.65 for brand-only/torn
  reads (0.68 broke alias recovery such as `lma-H` → `Telma-H` at exactly 0.65).
- **Scan diagnostics.** `ScanDiagnostics { photos: [{index, metrics, was_enhanced, gate}],
  was_enhanced, pre_api_rejected, gate_ms }` is attached to every `ScanResult` and shown in
  Settings → Last Scan Debug with the Not Sure reason (JSON).
- **UI** (`src/App.tsx`, `src/styles.css`, `src/types/ipc.ts`). Amber `Not Sure — Let's take a
  better photo` screen (white on `#92400e`), thumbnail with a problem badge ("Too Dark",
  "Shiny Glare", "Blurry", "Torn Strip — Need Back Side"…), Read Aloud of the coaching tip,
  and one-tap actions: torch-on retake, torch-off + tilt hint, add back photo ("Photo 1 saved —
  now scan the back" pill), steady retake, fresh scan. The session keeps up to 3 photos in a
  ref; `capture_photo(prefer_torch)` forwards `prefer_torch` to `CameraCaptureActivity`, which
  starts with the torch on when the device has a flash unit.
- **Eval runner.** Five buckets (`clean_full`, `torn_cut`, `poor_light`, `glare_foil`,
  `unreadable_negative`; the old names still parse), `front.jpg;back.jpg` multi-photo rows,
  exact/selective accuracy, coverage, safe Not Sure, true abstention on negatives, wrong-drug
  rate, local gate catches, avg/P95 latency, per-reason breakdown, wrong-drug and false
  clean-strip-abstention audits with metrics, per-photo table, and `--json-out` (schema 2).
  `--synthesize-stress --stress-out` writes deterministic `__poor_light`, `__glare_foil`,
  `__blurry`, `__torn_cut` variants and exits without a provider call.
- **Tests.** `cargo test --workspace` green: core-matcher 46 (+7 mobile_db), dawalens 19,
  db-builder 13, eval-runner 9. New coverage: dark/glare/flat/crisp gate routing, dim
  enhancement lift, torn `Telma` → `TornStripAmbiguous` then salt side → `Telma-H`,
  Metformin vs Telmisartan → `ConflictingPhotos`, selective accuracy + 100% negative
  abstention math, JSON shape, stress generator determinism. `cargo check --workspace`,
  `npx tsc --noEmit`, `npm run build`, empty `cargo tree -p dawalens | grep -i openssl`.
- **Release:** version bumped to **0.2.0** (`tauri.conf.json`, `src-tauri/Cargo.toml`,
  `package.json`) with `release-notes/v0.2.0.md`; the `v0.2.0` tag runs the release workflow.
- **Not verified by hand:** the Kotlin `prefer_torch` extra and the new screen were never run
  on the phone (no APK was rebuilt in this phase); thresholds are calibrated only against
  synthetic images, not real captures.

## Known open items
- Quality thresholds (`32` luma, `0.22` glare, `45` sharpness, `0.10` blob) come from the spec
  and synthetic tests; real phone captures may need recalibration via a `--json-out` run.
- The two Kotlin edits (`CameraCaptureActivity.kt`, `StripCameraPlugin.kt`) compile only in an
  Android build; no APK was built in Phase 12, so the torch-on retake path is unverified.
- Each release now needs `release-notes/v<version>.md`; without it the body is a plain commit
  list, so a missing file is a release-quality bug rather than a failure. Notes can be corrected
  after the run with `gh release edit <tag> --notes-file release-notes/<tag>.md`.
- Camera → scan → result has not been exercised end-to-end on the phone yet (needs a real strip; the free OpenCode fallback is the zero-key path). The new `save_settings` shape means the installed APK must be rebuilt before provider switching works on device.
- In-app camera verified on the phone (`RZCY91DT9QF`, 1080×2340): the activity launches from `capture_photo`, CameraX opens a live capture session (`CameraCaptureSession.onReady OPENED`), the torch pill is shown (flash unit detected) and the uiautomator bounds confirm nothing is clipped — `Close` 131–267, `Torch off` 131–267 (right edge 1038 of 1080), hint 1961–2066, `Take photo` 2066–2270 (204 px = 78 dp) with the gesture bar below it. Still to confirm by hand: torch beam, capture → scan → flip flow with a real strip.
- `CameraCaptureActivity` is deliberately not exported; launching it with `adb shell am start` therefore fails — drive capture through the app's button.
- Haptics and settings persistence not yet confirmed by hand on the device.
- Release APK is signed with the Android debug keystore — swap in a real keystore before any distribution.
- `gen/android` is generated and gitignored: the `localRelease` signing config there is lost if `tauri android init` is re-run.
- All Android Gradle build-tools present; JDK 25 works, switch to 17 only if Gradle complains.
- `npm install-scripts` blocks `esbuild` postinstall; builds still work.
- In-app updates: the app half has real targets (`v0.1.1` hand-built, `v0.1.2` built by the
  workflow, both with `.apk` + `SHA256SUMS.txt`), but the download → checksum → installer hand-off
  has still not been exercised on a phone. The database half still needs a `db-latest`
  `manifest.json` + `medicines.db.zst` in `dawalens-db`; the concurrent-download fix itself is
  unit-tested and not yet observed on a device.
- The app's database now lives only at `app_data_dir/medicines.db` and is downloaded — a fresh
  install has no DB until `ensure_db_installed` finishes, so the first scan needs a network.
- Repo state: Phase 12 code is `275ea84`; Phase 10 code was `3ce0844`, the CI fix `9eb9d6f`,
  tag `v0.1.2`, release notes `aa7bd52`. `v0.1.1` was hand-built; `v0.1.2` came from the
  workflow (its release body was replaced by hand afterwards).
- Release APKs and future update assets are still signed with the CI-generated **debug** keystore
  (`~/.android/debug.keystore`, storepass `android`): installable for testing, not for
  distribution. A real keystore needs repo secrets and a second signing config branch.
- The workflow depends on the runner image's SDK layout (`/usr/local/lib/android/sdk`, cmdline-tools
  present) and on `platforms;android-37.0`; if GitHub updates the image, the "Install Android NDK
  and platform" step is the one to re-check.
- The phone (`RZCY91DT9QF`) still runs 0.1.0, so Settings → Updates → Check for App Update now has
  a real newer release (0.1.2) to find; that download → checksum → installer hand-off on the phone
  is still unverified by hand.
- `src-tauri/gen/android` stays gitignored; the workflow's backup/restore step is what keeps the
  tracked customisations working, so re-check it if `tauri android init` changes its output.
- Phase 9 is compile/unit/build verified only: no submission has been exported or uploaded from a
  phone yet, and `create_submission_pr` has not run against a real `dawalens-db` (it needs a
  fine-grained PAT with `contents:write` + `pull_requests:write`). The GitHub Web fallback URL is
  built and URL-tested but was not opened on a device.
- `sidpi/dawalens-db` must accept `data/submissions/*.json` and `data/custom_overrides.csv` rows for
  the PR path to merge; the CSV header follows `CSV_COLUMNS` in `core-matcher/src/submission.rs` and
  should be reconciled with the repo's real file if it has one.
- Standing rule: keep `README.md` (§1.1 structure) and this file current with every phase.
