# DawaLens

Point the phone at an Indian medicine strip and get the salts, the plain-language use, the
Janaushadhi (PMBJP) alternative and its price. Matching is local and offline; a vision model
is only used to *read the print*, never to invent a medicine.

---

## 1. Architecture overview

| Layer | Where | What it does |
| --- | --- | --- |
| Recognition | `crates/core-matcher/src/providers/` | One `VisionProvider` trait, two implementations: **Gemini** (`gemini-3.5-flash-lite`, Google AI Studio) and **OpenCode Zen** (OpenAI-compatible chat completions, free vision models). `ProviderRouter` owns the route order, key skipping, `Retry-After` handling and failover. Any other OpenAI-compatible endpoint is the same client with a different `base_url`. |
| Matching | `crates/core-matcher/src/{normalizer,resolver}.rs`, SQLite | 252k brands + Janaushadhi generics in one SQLite file. `brands_fts` is an external-content **FTS5 trigram** index (`detail` left at its default — the trigram tokenizer turns 4+ char terms into internal phrases, so `detail='none'` silently rejects every real query). Recall runs precision-first index lookups (exact brand, prefix range, exact salt+release) and then one cheap per-token trigram probe, capped at 150 candidates; ranking is deterministic: 0.55 brand (form/release words stripped), 0.35 canonical salt, 0.10 strength/release. |
| Safety gates | `resolver.rs` | The model's transcription is never trusted blindly. An ambiguous fragment returns `FlipStripRequired` (photograph the other side), a blurry/cut/low-confidence read returns `RetakeRequired`. A generic is only offered on an **exact** canonical-salt **and** release join — `SR` never joins to an `IR` generic. |
| App | `src/` (React 19), `src-tauri/` (Tauri v2), `src-tauri/gen/android/.../CameraCaptureActivity.kt` | Elderly-first portrait UI (18–20 px body, 48 px+ targets), in-app CameraX capture with a torch toggle, offline search, provider settings drawer, read-aloud. |

Flow: photo → `image_prep` (longest edge 1400 px, JPEG q85) → `ProviderRouter.extract` →
`resolver` (local SQLite) → optional translation **only** of the verified SQLite category and
purpose.

### 1.1 Repository & build structure

One Cargo workspace holds every Rust crate; the UI is a Vite + React build that Tauri embeds.

| Path | Crate / artifact | Role |
| --- | --- | --- |
| `crates/core-matcher/` | `core-matcher` | Pure library: `normalizer` (salt key, release type), `resolver` (FTS5 schema, candidate retrieval, scoring, safety gates, `NotSure` abstention), `pipeline` (gate → per-photo extraction → resolve → coaching), `models`, `image_prep`, `image_quality` (on-device gate, gamma/contrast/unsharp enhancement), `guidance` (bundled English + 7-language Not Sure copy), `json_guard`, `submission` (`dawalens-db` JSON/CSV formatter), `providers/{gemini,opencode_zen,router}`. No Tauri, no globals. |
| `crates/db-builder/` | `db-builder` | CLI that turns CSVs into `medicines.db`: `columns` (auto-detection) → `clean` (price/`NA` cleanup) → `classify` (badge table) → `ingest` (single transaction, FTS rebuild, `optimize` + `VACUUM`). |
| `crates/eval-runner/` | `eval-runner` | Benchmark CLI: `cli` → `bench` → `report`, with `truth` parsing the ground-truth CSV (five photo buckets, `front.jpg;back.jpg` multi-photo rows) and `stress` generating deterministic poor-light/glare/blurry/torn calibration photos. Reports Markdown **and** JSON (`--json-out`). |
| `crates/tauri-plugin-apk-installer/` | `tauri-plugin-apk-installer` | Android bridge to `ApkInstallerPlugin.kt` (`register_android_plugin` + `run_mobile_plugin`). No Gradle module of its own — the Kotlin sits in the app module; desktop builds compile to no-op stubs. |
| `src-tauri/` | `dawalens` (lib + bin) | Tauri v2 app. `lib.rs` (plugin registration, `invoke_handler`), `commands.rs` (IPC incl. `UserSettings`), `db_bootstrap.rs` (app-data paths), `db_updater.rs` (database download + hot-swap), `app_updater.rs` (GitHub-release APK updater), `submissions.rs` (missing-strip draft/export/GitHub PR), `download_guard.rs` (single-flight download lock), `camera.rs` (CameraX capture bridge). Config in `tauri.conf.json`, ACL in `capabilities/default.json`. |
| `src/` | Vite + React 19 | `App.tsx` (home, scanning, result, amber **Not Sure** coaching screen, flip gate, search, settings sheet), `components/SubmitMedicineSheet.tsx` (missing/misread strip form), `styles.css`, `types/ipc.ts` (mirrors the Serde shapes incl. `NotSureInfo`/`ScanDiagnostics`), `lib/tauriApi.ts` (typed `invoke` wrappers + progress listeners). |
| `src-tauri/gen/android/` | generated, mostly untracked | The Android shell. Only the customised files are tracked (7 paths): `app/build.gradle.kts` (the `localRelease` signing config), `app/src/main/AndroidManifest.xml`, `res/values/themes.xml`, `res/xml/file_paths.xml`, and the bridge sources `CameraCaptureActivity.kt`, `StripCameraPlugin.kt`, `ApkInstallerPlugin.kt`. Everything else, `MainActivity.kt` included, is gitignored and regenerated by `tauri android init` — a forced re-init would overwrite the tracked files. |
| `src-tauri/resources/` | empty by design | No database ships with the app: `*.db` is gitignored and the APK carries no seed. `db-builder` still defaults its `--out` here for local builds and for `crates/core-matcher/tests/mobile_db.rs`. |
| `data/` | gitignored | `data/raw/` Kaggle exports, `data/sample_*.csv` seeds, `data/eval_ground_truth.example.csv`. |
| `release-notes/` | Markdown | One file per release, `v<version>.md`, with the hand-written notes the workflow publishes as the GitHub release body (e.g. `release-notes/v0.1.2.md`). |
| `.github/workflows/release.yml` | GitHub Actions | On a `v*` tag: builds the aarch64 APK (fresh `tauri android init` + the tracked `gen/android` customisations), checks it with `zipalign`, and attaches `dawalens-arm64-v8a.apk` + `SHA256SUMS.txt` and the matching `release-notes/v<version>.md` body to that release. |

Build flow:

1. `cargo run --release -p db-builder -- --compress` → `medicines.db` and `medicines.db.zst`.
2. Publish both to the `dawalens-db` release as `manifest.json` (`version`, `sha256_zst`,
   `sha256_db`, `brand_count`, `compressed_bytes`, …) plus the `.zst` asset.
3. `npm run build` emits `dist/`; `npm run tauri android build -- --apk --target aarch64`
   cross-compiles the workspace to `aarch64-linux-android`, bundles `dist/`, and produces one
   universal APK.
4. First launch with no local DB runs `ensure_db_installed`, which downloads from
   `dawalens-db`; later refreshes use the same downloader from **Settings → Updates**.

Build outputs, all gitignored: `target/`, `dist/`, `node_modules/`, and
`src-tauri/gen/android/app/build/` (APK at `.../outputs/apk/universal/release/app-universal-release.apk`).

---

## 2. Building `medicines.db` (253k Indian medicines)

`db-builder` auto-detects column names, so one binary ingests the Kaggle A-Z export, the
usage/side-effects export and the hand-written sample CSVs.

```bash
# 1. Download the two public Kaggle exports (no account/token needed)
mkdir -p data/raw/kaggle_az_india data/raw/kaggle_all_india
curl -L -o data/raw/kaggle_az_india/az.zip \
  https://www.kaggle.com/api/v1/datasets/download/shudhanshusingh/az-medicine-dataset-of-india
curl -L -o data/raw/kaggle_all_india/uses.zip \
  https://www.kaggle.com/api/v1/datasets/download/mohamedshuhaib/healtcare-dataset
(cd data/raw/kaggle_az_india && unzip -oq az.zip)
(cd data/raw/kaggle_all_india && unzip -oq uses.zip)

# 2. Build + compress (release build: ~16 s for 253,973 rows)
cargo run --release -p db-builder -- --compress
```

| Flag | Default | Meaning |
| --- | --- | --- |
| `--brands` | `data/raw/kaggle_az_india` | CSV file(s) or directories; provides name, composition, price, pack, manufacturer, type, discontinued |
| `--uses` | `data/raw/kaggle_all_india` | Optional CSV(s) joined by medicine name for `use0..use4` + `Therapeutic Class` |
| `--generics` | `data/sample_janaushadhi.csv` | PMBJP Janaushadhi CSV |
| `--out` | `src-tauri/resources/medicines.db` | Output database |
| `--version-label` | `v3-kaggle-253k` | Written to `src-tauri/resources/db_version.txt` |
| `--category` | `all` | `allopathy` excludes Homeopathy/Ayurveda rows |
| `--compress` | off | Also write `medicines.db.zst` (this is the asset you upload to the `dawalens-db` release) |
| `--limit` | — | Stop after N rows, for smoke tests |

Measured on this machine with both exports:

| | |
| --- | --- |
| rows read / inserted | 253,973 → 252,660 (1,313 exact duplicates dropped) |
| uses enrichment | 225,910 rows |
| `medicines.db` | 119.4 MB |
| `medicines.db.zst` | 25.2 MB (published as the `dawalens-db` release asset) |
| build time | ~16 s ingest + ~8 s zstd level 12 |
| resolver latency | 0.93–1.47 ms per scan (release build, gate strips) |

Pipeline: detected columns → price cleanup (`₹`, `Rs.`, commas, `NA` → `NULL`) →
`core_matcher::normalizer` for `canonical_salt_key` / `brand_name_norm` / `release_type`
(`SR ER XR CR XL PR MR DT MD OD`, default `IR`) → rule-based `plain_category` → ≤160-char
`common_use_en` → dedupe on `(brand, salt, release, pack)` preferring available + priced rows →
one transaction with `synchronous=OFF` / `journal_mode=MEMORY` → single
`brands_fts` rebuild → `optimize` + `VACUUM`.

The badge classifier is a fixed salt-keyword table (metformin → `Sugar (Diabetes)`, telmisartan
→ `Blood Pressure (BP)`, aspirin/clopidogrel → `Heart / Blood Thinner`, atorvastatin →
`Cholesterol`, paracetamol/nimesulide → `Fever / Pain`, pantoprazole/domperidone →
`Acidity / Gas`, levothyroxine → `Thyroid`, cetirizine/montelukast → `Allergy / Cold`,
amoxicillin/azithromycin → `Antibiotic (Infection)`, calcium/vitamin → `Vitamin / Supplement`),
then the dataset's `use` text, then `Therapeutic Class`, else `General Medicine`. Zero LLM calls.

Mobile: nothing is bundled. The APK carries the UI and the Rust libraries only; the database
arrives on first launch from the `dawalens-db` GitHub Release. `ensure_db_installed` →
`db_updater` streams `medicines.db.zst` to `medicines.db.tmp`, verifies both SHA-256 digests,
unpacks it with pure-Rust `ruzstd`, renames it into place and swaps the live `Connection` — no
restart. Settings → Updates runs the same path, so a newer database needs no new APK.

Sample data still works for tests:

```bash
cargo run --release -p db-builder -- \
  --brands data/sample_50_indian_medicines.csv \
  --uses /nonexistent \
  --generics data/sample_janaushadhi.csv \
  --out data/medicines.db --db-version-out data/db_version.txt --version-label test
```

Same file is used by the benchmark CLI (`--db`), so benchmarks and the phone see identical data.

---

## 3. Provider configuration

| Provider | Key | Endpoint |
| --- | --- | --- |
| Gemini | `GEMINI_API_KEY` | fixed Google Generative Language endpoint |
| OpenCode Zen | `OPENCODE_API_KEY` | `https://opencode.ai/zen/v1` (override with `--base-url`) |
| Custom OpenAI-compatible | any variable via `--api-key-env` | your `--base-url` |

For CLI work:

```bash
export GEMINI_API_KEY="…"
export OPENCODE_API_KEY="…"
```

The second key lets a run fail over, but the benchmark deliberately uses one provider at a time.

On the phone, open **Settings** in the app: pick Gemini or OpenCode, paste the key (stored in
this device's encrypted-free `tauri-plugin-store` file, never in the APK), choose a model from
the chips or type any vision model ID, and optionally change the OpenCode base URL under
*Advanced*. Keys entered there are what the app uses for every scan.

---

## 4. Android setup & APK packaging (Tauri v2)

### 4.1 Prerequisites

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi

export JAVA_HOME="$HOME/Android/jdk"                     # JDK 17+ (25 works with Gradle 9)
export ANDROID_HOME="$HOME/AppData/Local/Android/Sdk"    # Android SDK
export NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"        # any NDK r26+
```

`NDK_HOME` is required — Tauri's Gradle plugin cross-compiles `libdawalens_lib.so` with the
NDK toolchain.

### 4.2 Initialize the Android project (once)

```bash
npm install
npm run tauri android init
```

### 4.3 Manifest permissions

`src-tauri/gen/android/app/src/main/AndroidManifest.xml` must contain (they are already
present in this repository):

```xml
<uses-permission android:name="android.permission.CAMERA" />
<uses-permission android:name="android.permission.INTERNET" />
<uses-permission android:name="android.permission.VIBRATE" />
<uses-permission android:name="android.permission.REQUEST_INSTALL_PACKAGES" />

<uses-feature android:name="android.hardware.camera" android:required="true" />
<uses-feature android:name="android.hardware.camera.autofocus" android:required="false" />
<uses-feature android:name="android.hardware.camera.flash" android:required="false" />
```

`CAMERA` is requested at runtime by `CameraCaptureActivity` (CameraX preview + torch); the
flash/autofocus features are optional so phones without them can still install.

`REQUEST_INSTALL_PACKAGES` lets the in-app updater hand a downloaded APK to Android's package
installer. The APK is shared through the `androidx.core.content.FileProvider` declared in the
same manifest (`${applicationId}.fileprovider`), whose `res/xml/file_paths.xml` exposes
`<cache-path name="apk_updates" path="updates/" />` — the folder
`app_updater::download_and_install_app_update` writes to.

### 4.3.1 In-app updates

The Settings sheet carries two independent update cards:

- **Medicine database** — `check_db_update` reads the `manifest.json` of the `dawalens-db`
  `db-latest` release and compares its `version` with the installed `db_version.txt`;
  `download_full_database` streams `medicines.db.zst`, verifies both SHA-256 digests, unpacks
  it with pure-Rust `ruzstd` and hot-swaps the live SQLite connection.
- **App software** — `check_app_update` reads
  `https://api.github.com/repos/<owner>/<repo>/releases/latest`, prefers the `.apk` asset that
  matches the device ABI (falling back to `universal`), and
  `download_and_install_app_update` verifies an optional `SHA256SUMS.txt` before opening the
  package installer. When Android asks for "install unknown apps" permission, the sheet offers
  **Install Downloaded Update** so the APK is not downloaded twice.

Both sources are editable under **Settings → Advanced: update sources** without rebuilding the
APK; the compile-time defaults come from `DAWALENS_DB_MANIFEST_URL` and `DAWALENS_APP_REPO`
(`src-tauri/src/db_updater.rs`, `src-tauri/src/app_updater.rs`).

One download runs at a time. `db_updater` and `app_updater` share `download_guard::DownloadGuard`
(an `AtomicBool` held by an RAII guard), so a duplicate call — StrictMode's double mount, a
double tap, or the first-launch `ensure_db_installed` overlapping a manual update — returns
`DOWNLOAD_ALREADY_IN_PROGRESS` instead of starting a second stream. Each run writes
`medicines-<id>.db.zst.part` (stale parts are deleted on startup) and emits one throttled
(`180 ms`), monotonic 0–100 % series with `download_id` + `seq`:
`downloading 0–75`, `verifying 78`, `extracting 80–96`, `swapping 98`, `ready 100`.
`get_db_download_state` lets a remounted Settings sheet resume the run it can see.

A release in the app repo must carry an `.apk` asset. Naming it with the ABI
(`dawalens-arm64-v8a.apk`) makes `select_release_assets` prefer an exact match over the
`universal` fallback, and a `SHA256SUMS.txt` whose line is `<sha256>  <asset name>` makes the
download verified; the tag must be valid semver (`v0.1.1`) and greater than the installed
version. The `v0.1.1` release is the first one published this way.

### 4.3.2 Submitting a missing or misread strip

The resolver never guesses. A scan below the hard score floor (0.65) or with zero active-ingredient
overlap returns `NotInDatabase` rather than an unrelated medicine, and those screens — plus the
blurry/glare retake and reverse-side flip prompts — offer **Submit Missing Medicine**. The Verified
result carries a muted **Wrong medicine? Submit correction** link.

- `core_matcher::submission` builds the payload deterministically: `canonical_salt_key` comes from
the same `normalizer` the resolver uses, the filename is a lowercase `<brand>-<unix>.json` slug, and
the CSV row matches `data/custom_overrides.csv`. Unset optional fields are omitted, never `null`.
- `draft_submission_from_scan` pre-fills from the last `StripExtraction` with no network call;
**Auto-Read Photo for Form** runs the configured vision provider over the photo to read only
visible brand/salt/strength text.
- `preview_submission_artifacts` renders the exact file in the sheet; `export_submission_files`
writes JSON, TXT or CSV under `<app_data>/submissions/` and keeps an optional strip JPEG beside it
on the phone only.
- `create_submission_pr` needs a fine-grained PAT (**Settings → Advanced: medicine submissions**,
`contents:write` + `pull_requests:write` on that repo only). It branches `submission/<slug>`,
commits `data/submissions/<slug>.json` and opens the PR. Without a token the sheet falls back to
**Copy JSON**, **Copy CSV Row** and **Upload via GitHub Web (No Token)**
(`github.com/<repo>/new/main?filename=…&value=…`, opened with `tauri-plugin-opener`). The raw strip
photo is never uploaded.
- Defaults: repo `sidpi/dawalens-db` (`DAWALENS_DB_REPO` or the Settings field; the
`YOUR_GITHUB_USERNAME/...` placeholder falls back), and no token is compiled into the app — it lives
in `tauri-plugin-store`.

### 4.4 Run on a USB device

```bash
adb devices          # confirm the phone is listed and authorised

npm run tauri android dev
```

`android dev` starts the Vite dev server for hot reload. If your machine only binds loopback
(common on Windows), add `adb reverse tcp:1420 tcp:1420` so the phone can reach it.

### 4.5 Build an installable APK

```bash
npm run tauri android build -- --apk --target aarch64
# → src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk
adb install -r src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk
```

`gen/android/app/build.gradle.kts` wires a `localRelease` signing config to the debug
keystore for local installs; swap in a real keystore before distributing. Release builds are
non-debuggable and 16 KB page-size compatible (`zipalign -c -P 16 -v 4` on the APK).

### 4.6 Release automation (no hand-built APK)

`.github/workflows/release.yml` runs on any `v*` tag (and on manual dispatch, which only uploads
a workflow artifact). It:

1. refuses to build when the tag and `src-tauri/tauri.conf.json` versions disagree;
2. installs Node 22, stable Rust with the `aarch64-linux-android` target, Temurin 17 and NDK
   `28.2.13676358`;
3. regenerates the gitignored `gen/android` with `npx tauri android init` — after backing up the
   seven tracked files and restoring them over the generated project (CameraX activity, the
   camera/installer Kotlin plugins, `AndroidManifest.xml`, theme, FileProvider paths, the
   `localRelease` signing config);
4. creates the debug keystore CI needs, builds `--apk --target aarch64`, verifies it with
   `zipalign -c -P 16` and prints `aapt2 dump badging`;
5. publishes `dawalens-arm64-v8a.apk` and `SHA256SUMS.txt` (the format `app_updater` verifies) to the
   tag's release, with the release body taken from `release-notes/v<version>.md`; a tag without
   such a file falls back to a checklist of the commits since the previous tag plus a
   `Full Changelog` compare link.

So a release needs two things: the version bumped in `tauri.conf.json` (the tag must match it),
and a `release-notes/v<version>.md` describing the change in plain language. Tag the commit that
matches both: `git tag v0.2.0 && git push origin v0.2.0`. The notes file can be fixed after the
run with `gh release edit v0.1.2 --notes-file release-notes/v0.1.2.md`.

---

### 4.7 Photo quality gate, enhancement and the "Not Sure" path

Every photo is inspected **on the device** before a vision provider is called
(`crates/core-matcher/src/image_quality.rs`). The centre ROI (inner 70% width x 50% height, the
camera guide box) yields four metrics: `mean_luma`, `dark_pixel_ratio` (luma < 35),
`glare_pixel_ratio` (luma > 245) and `sharpness_score` (variance of a 3x3 Laplacian on a
480px-wide copy). A contiguous blown-out specular blob over 10% of the ROI also counts as glare.

| Outcome | Rule | Effect |
| --- | --- | --- |
| `TooDark` | `mean_luma < 32` or `dark_pixel_ratio > 0.65` | local `NotSure`, torch action |
| `HeavyGlare` | `glare_pixel_ratio > 0.22` or specular blob > 0.10 | local `NotSure`, flash-off/tilt action |
| `BlurryOrTooFar` | `sharpness_score < 45` | local `NotSure`, hold-steady action |
| Enhanced | `32 <= mean_luma < 85`, or 2nd–98th percentile spread < 60 | gamma 0.65 + percentile stretch + unsharp mask, then upload |
| Accepted | everything else | upload unchanged |

All limits live in `QualityThresholds` so they can be recalibrated from the JSON/`image
quality` rows of a benchmark run without touching the algorithms. Enhancement and resizing both
stay inside the existing EXIF-upright, 1600px contract in `image_prep.rs`.

`ResolutionStatus::NotSure(NotSureInfo)` is the zero-guess answer. Its `reason` is a tagged
union (`too_dark`, `heavy_glare`, `blurry_or_too_far`, `torn_strip_ambiguous`,
`conflicting_photos`, `low_confidence`, `not_in_database`) and every payload carries
`headline_en`, `coaching_tip_en`, `recommended_action` and `can_append_photo`. Resolver rules:

- two photos whose printed salts share no ingredient abstain as `conflicting_photos` — it never
averages or picks one;
- a cut strip with no printed salt that matches several compositions within 0.18 score abstains
as `torn_strip_ambiguous` (with `possible_variants`), while a clearly printed salt side resolves
salt-only with `identified_by_salt_only: true`;
- confidence below 0.60 without a printed salt abstains as `low_confidence`;
- verification floors are 0.68 with salt evidence and 0.65 for brand-only/torn reads, and a
zero active-ingredient overlap still disqualifies outright.

Coaching text ships in the APK (`guidance.rs`) for English, Hindi, Tamil, Telugu, Marathi,
Bengali and Kannada, so a local rejection never waits for a network translation.

On the phone the amber **Not Sure — Let's take a better photo** screen shows the photo, a
badge naming the problem, a Read Aloud button and one-tap recovery: `enable_torch_and_retake`
starts the camera with the torch on, `disable_flash_and_tilt` leaves it off and shows a tilt
hint on the viewfinder, `add_back_photo` keeps the photo ("Photo 1 saved — now scan the back")
and appends the next shot, `hold_steady_retake` / `fresh_scan` start a clean retake. The torch
choice travels to `CameraCaptureActivity` as the `prefer_torch` extra. Settings → Last Scan
Debug shows each photo's metrics, `was_enhanced`, gate time and the `NotSure` reason.

---

## 5. iOS setup (macOS only)

```bash
npm run tauri ios init
npm run tauri ios dev          # or: npm run tauri ios build
```

Add the camera reason to `src-tauri/gen/apple/*/Info.plist` (the app does not open the
camera without it):

```xml
<key>NSCameraUsageDescription</key>
<string>DawaLens uses the camera to read the medicine name printed on the strip.</string>
```

Signing, `xcode-select --install` and an Apple developer team are still needed for a device
build.

---

## 6. Running real-world robustness benchmarks

Photos live in a folder; a CSV says what each photo really is:

```csv
filename,expected_brand,expected_canonical_salt,expected_release_type,photo_type
telma40_cut_front.jpg;telma40_cut_back.jpg,Telma 40,Telmisartan 40mg,IR,torn_cut
blank_strip.jpg,,,,unreadable_negative
```

`photo_type` is one of `clean_full`, `torn_cut`, `poor_light`, `glare_foil` or
`unreadable_negative` (the old `full` / `foil_back` / `cut_strip` / `dim_light` names still
parse). Semicolon-separated filenames make one multi-photo row, so a torn strip's front and
back are benchmarked as a single scan. On `unreadable_negative` rows the expected salt is
empty and the only correct output is `NotSure`.

See `data/eval_ground_truth.example.csv` for the shipped example, including the LASA pairs
(`Telma 40` vs `Telma-H`, `Glycomet 500 SR` vs `Glycomet-GP 2`) and two negatives.

```bash
# Calibrate on synthetic stress photos first (no key, no database needed)
cargo run -p eval-runner -- \
  --images data/eval_images --synthesize-stress --stress-out data/eval_stress

# Gemini baseline
cargo run -p eval-runner -- \
  --images data/eval_images \
  --ground-truth data/eval_ground_truth.example.csv \
  --provider gemini --rpm 10 \
  --out reports/robustness-gemini.md --json-out reports/robustness-gemini.json

# OpenCode Zen, compared with the same JSON schema
cargo run -p eval-runner -- \
  --images data/eval_images \
  --ground-truth data/eval_ground_truth.example.csv \
  --provider opencode --model deepseek-v4.1-flash-free --rpm 10 \
  --out reports/robustness-opencode.md --json-out reports/robustness-opencode.json
```

Flags: `--images`, `--ground-truth`, `--db`, `--provider`, `--model`, `--base-url`,
`--api-key-env`, `--rpm`, `--out`, `--json-out`, `--synthesize-stress`, `--stress-out`.

`--synthesize-stress` writes four deterministic variants per clean photo (`__poor_light`,
`__glare_foil`, `__blurry`, `__torn_cut`) into `--stress-out`, then exits without calling a
provider — the fastest way to tune `QualityThresholds` on this machine.

The Markdown report has an **Overall** row plus one per `photo_type` with:

- **Exact accuracy** — correct salt + release out of readable photos.
- **Selective accuracy** — correct out of every `Verified`, i.e. trust when it commits.
- **Coverage** — `Verified` out of readable photos.
- **Safe Not Sure** — abstentions out of tested photos (the true abstention rate on
  `unreadable_negative` rows, target 100%).
- **Wrong drug** — `Verified` with a different salt or release (target 0%).
- **Local gate** — photos answered by the on-device quality gate before any provider call,
  with count and share.
- **Avg / P95 latency** in ms.

It also prints the per-reason abstention breakdown (`too_dark`, `heavy_glare`,
`blurry_or_too_far`, `torn_strip_ambiguous`, `conflicting_photos`, `low_confidence`,
`not_in_database`), a failure audit of every wrong-drug case and every false abstention on
`clean_full` strips with that photo's `ImageQualityMetrics`, and a per-photo table.
`--json-out` writes the same numbers as machine-readable JSON (`schema_version: 2`) for
graphing or comparing `--provider gemini` against `--provider opencode`.

---

## 7. Checks

```bash
cargo test --workspace
cargo check --workspace
cargo tree | grep -i openssl     # must be empty: rustls-tls + rusqlite bundled
npm run build
```

### 7.1 Ingestion gate (real 253k database)

`crates/core-matcher/tests/mobile_db.rs` runs against `src-tauri/resources/medicines.db` and
skips itself when that file has not been built. It asserts, per strip, that the row resolves,
the salt key matches the runtime normalizer, the badge and purpose are filled, and the lookup
fits a phone frame budget:

| Strip | Expected | Release | Badge |
| --- | --- | --- | --- |
| `Sumo Tablet` | Nimesulide 100mg + Paracetamol 325mg | IR | Fever / Pain |
| `Dolo 650` | Paracetamol 650mg | IR | Fever / Pain |
| `Telma 40` | Telmisartan 40mg | IR | Blood Pressure (BP) |
| `Telma 80-H` | Hydrochlorothiazide 12.5mg + Telmisartan 80mg | IR | Blood Pressure (BP) |
| `Glycomet 500 SR` | Metformin 500mg | **SR** | Sugar (Diabetes) |
| `Pan 40` | Pantoprazole 40mg | IR | Acidity / Gas |
| `Pan-D` | Domperidone 30mg + Pantoprazole 40mg | **PR** | Acidity / Gas |

```bash
# behavioural gate + trigram recall + latency (debug prints timings)
cargo test -p core-matcher --test mobile_db -- --nocapture

# the numbers quoted above are release numbers
cargo test --release -p core-matcher --test mobile_db -- --nocapture
```

Note: this Kaggle export has no `Telma-H`; its HCTZ partner is `Telma 80-H Tablet`, and a bare
`Telma` read still triggers `FlipStripRequired` between the 20/40/80/80-H strengths.
