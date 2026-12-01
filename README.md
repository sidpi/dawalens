# DawaLens

Point the phone at an Indian medicine strip and get the salts, the plain-language use, the
Janaushadhi (PMBJP) alternative and its price. Matching is local and offline; a vision model
is only used to *read the print*, never to invent a medicine.

---

## 1. Architecture overview

| Layer | Where | What it does |
| --- | --- | --- |
| Recognition | `crates/core-matcher/src/providers/` | One `VisionProvider` trait, two implementations: **Gemini** (`gemini-3.5-flash-lite`, Google AI Studio) and **OpenCode Zen** (OpenAI-compatible chat completions, free vision models). `ProviderRouter` owns the route order, key skipping, `Retry-After` handling and failover. Any other OpenAI-compatible endpoint is the same client with a different `base_url`. |
| Matching | `crates/core-matcher/src/{normalizer,resolver}.rs`, SQLite | Brands + Janaushadhi generics in one SQLite file. `brands_fts` is an external-content **FTS5 trigram** index, so a cut or missing prefix still recalls (`comet GP 2` → `Glycomet-GP 2`). Recall is trigram + `LIKE`; the ranking is deterministic: 0.55 brand, 0.35 canonical salt, 0.10 strength/release. |
| Safety gates | `resolver.rs` | The model's transcription is never trusted blindly. An ambiguous fragment returns `FlipStripRequired` (photograph the other side), a blurry/cut/low-confidence read returns `RetakeRequired`. A generic is only offered on an **exact** canonical-salt **and** release join — `SR` never joins to an `IR` generic. |
| App | `src/` (React 19), `src-tauri/` (Tauri v2), `src-tauri/gen/android/.../CameraCaptureActivity.kt` | Elderly-first portrait UI (18–20 px body, 48 px+ targets), in-app CameraX capture with a torch toggle, offline search, provider settings drawer, read-aloud. |

Flow: photo → `image_prep` (longest edge 1400 px, JPEG q85) → `ProviderRouter.extract` →
`resolver` (local SQLite) → optional translation **only** of the verified SQLite category and
purpose.

---

## 2. Rebuilding `medicines.db`

```bash
cargo run -p db-builder -- \
  --brands data/sample_50_indian_medicines.csv \
  --generics data/sample_janaushadhi.csv \
  --out src-tauri/resources/medicines.db
```

* For the full Kaggle *Indian Medicine Dataset*, pass it as `--brands`; it must keep the same
  column names (`brand_name, manufacturer, price_inr, pack_size, raw_composition,
  release_type, dosage_form, therapeutic_class, plain_category, common_use_en`).
  `--generics` takes the PMBJP Janaushadhi CSV.
* The database ships **inside** the APK, so after rebuilding it bump
  `src-tauri/resources/db_version.txt` — the app re-seeds its copy on the next launch.
* Same file is used by the benchmark CLI (`--db`), so benchmarks and the phone see identical
  data.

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

<uses-feature android:name="android.hardware.camera" android:required="true" />
<uses-feature android:name="android.hardware.camera.autofocus" android:required="false" />
<uses-feature android:name="android.hardware.camera.flash" android:required="false" />
```

`CAMERA` is requested at runtime by `CameraCaptureActivity` (CameraX preview + torch); the
flash/autofocus features are optional so phones without them can still install.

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
