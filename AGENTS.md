# DawaLens — project instructions

## Documentation must stay current
- Every phase of work updates **both** `README.md` and `PROGRESS.md`.
  - `README.md` §1.1 "Repository & build structure" describes the current tree, crates, tracked
    Android files and build flow — refresh it whenever files, crates, defaults or the download
    pipeline change.
  - `PROGRESS.md` gets a new `## Phase N` section (what changed, why, what was measured) and its
    `## Known open items` list is corrected, including the current commit hash.
- Never leave a README claim that the code contradicts (for example "the seed is embedded in the
  APK"): verify against the files before writing.

## Commits
- Conventional subject lines (`feat:`, `fix:`, `docs:`), lowercase, imperative.
- **No AI attribution** in commit messages: no `Generated with Codebuff`, no `Co-Authored-By`.
- `src-tauri/gen/` is gitignored; files under it that the build depends on (the `.kt` bridges,
  `AndroidManifest.xml`, `res/xml/file_paths.xml`, `themes.xml`, `app/build.gradle.kts`) are
  tracked with `git add -f` and must stay tracked.

## Build and verification
- Checks: `cargo check --workspace`, `cargo test --workspace`, `npm run build`, and an empty
  `cargo tree -p dawalens | grep -i openssl` (no `openssl`, no `zstd-sys`).
- Android: `npx tauri android build --apk --target aarch64` from `src-tauri/`, then
  `zipalign -c -P 16 -v 4` on the APK and `adb install -r` on the phone.
- No database is bundled: `src-tauri/resources/` stays empty and the app downloads
  `medicines.db.zst` from the `dawalens-db` release.
