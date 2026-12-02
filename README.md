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
| `--compress` | off | Also write `medicines.db.zst` (embedded in the APK) |
| `--limit` | — | Stop after N rows, for smoke tests |

Measured on this machine with both exports:

| | |
| --- | --- |
| rows read / inserted | 253,973 → 252,660 (1,313 exact duplicates dropped) |
| uses enrichment | 225,910 rows |
| `medicines.db` | 119.4 MB |
| `medicines.db.zst` | 25.2 MB (this is what ships) |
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

Mobile: the app compares the bundled `db_version.txt` with the phone's copy and re-seeds when
they differ. If `resources/medicines.db.zst` exists, `build.rs` embeds the compressed seed and
the app streams it out with pure-Rust `ruzstd` to `medicines.db.tmp`, then renames atomically.
Keep the raw `.db` **and** the `.zst`: the builder needs the raw one, the APK needs the `.zst`.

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

## 6. Running Round 1 benchmarks

Photos live in a folder; a CSV says what each photo really is:

```csv
filename,expected_brand,expected_canonical_salt,expected_release_type,photo_type
telma40_front.jpg,Telma 40,Telmisartan 40mg,IR,full
```

`photo_type` is one of `full`, `foil_back`, `cut_strip`, `dim_light`.
See `data/eval_ground_truth.example.csv` for 12 rows including the LASA pairs
(`Telma 40` vs `Telma-H`, `Glycomet 500 SR` vs `Glycomet-GP 2`).

```bash
# Gemini baseline
cargo run -p eval-runner -- \
  --images data/eval_images \
  --ground-truth data/eval_ground_truth.example.csv \
  --provider gemini \
  --rpm 10 \
  --out reports/round1-gemini.md

# OpenCode Zen
cargo run -p eval-runner -- \
  --images data/eval_images \
  --ground-truth data/eval_ground_truth.example.csv \
  --provider opencode \
  --model deepseek-v4.1-flash-free \
  --rpm 10 \
  --out reports/round1-opencode.md

# Any OpenAI-compatible endpoint
cargo run -p eval-runner -- \
  --images data/eval_images \
  --ground-truth data/eval_ground_truth.example.csv \
  --provider custom \
  --base-url https://example.com/v1 \
  --model my-vision-model \
  --api-key-env MY_VISION_KEY
```

Flags: `--images`, `--ground-truth`, `--db`, `--provider`, `--model`, `--base-url`,
`--api-key-env`, `--rpm`, `--out`. `cargo run -p eval-runner -- --help` lists them all.

Every run prints a Markdown report (and writes it with `--out`) containing the provider,
model, base URL, database path and timestamp, a summary table for **Overall** plus each
`photo_type`, and a failure audit listing every **dangerous wrong-drug** case (target: 0) and
every provider/API error with the file, photo type, expected and predicted/actual value.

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
