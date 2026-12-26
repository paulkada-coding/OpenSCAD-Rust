# Review guide: `release-installer` (Distribution, installer, in-app update)

> Written when the app was called OpenSCAD-Rust. It is PromptSCAD since version 0.5.0.

Branch: `release-installer` (from `main` at `1f4486d`).

## Summary

Implemented Windows distribution infrastructure for **OpenSCAD-Rust** (`docs/next-steps.md` §3.6, parts A–E):

- **Application icon and Windows metadata (`crates/app`)**: added `crates/app/assets/generate_icon.ps1` (pure PowerShell / `System.Drawing`) generating `icon.png` (256×256) and multi-resolution `icon.ico` (16/32/48/256 px), embedded into `app.exe` via Windows-only `build.rs` (`winresource`), attached to the eframe window via `ViewportBuilder::with_icon`, and unified the window title under a single `APP_NAME` (`"OpenSCAD-Rust"`) constant.
- **Per-user Inno Setup installer (`installer/OpenSCAD-Rust.iss`)**: installs per user without administrator rights (`PrivilegesRequired=lowest`) into `{localappdata}\Programs\OpenSCAD-Rust` with a fixed `AppId` GUID, installs `OpenSCAD-Rust.exe` and `scadr.exe` alongside `LICENSE` and `README.md`, creates a Start menu shortcut, offers optional unchecked desktop shortcut and `HKCU`-only `.scad` file association tasks, and supports silent updates with `/RELAUNCH`.
- **In-app updater (`crates/app/src/update.rs`, `settings.rs`, `app.rs`)**: checks GitHub Releases (`paulkada-coding/OpenSCAD-Rust`) using `ureq` (rustls) + `serde_json` + `semver` + `sha2` in background threads with 10 s connect / 60 s read timeouts and rate-limit (403/429) handling; verifies `SHA256SUMS.txt` before running any downloaded installer; reuses `AfterUnsaved` for unsaved editor edits; detects Inno Setup installs via `unins000.exe` (portable/`cargo run` builds open the release page instead); adds Settings → Updates (`#[serde(default)]`-compatible with existing `app.ron`), non-blocking top notice banner, status-bar download progress with Cancel, and Help menu ("Check for updates…", "About OpenSCAD-Rust").
- **GitHub Release workflow (`.github/workflows/release.yml`)**: triggers on `v*` tags (creates GitHub Release with generated notes, pre-release detection for `-` suffixes, `contents: write` scoped only to the `release` job) and `workflow_dispatch` (dry-run uploading workflow artifacts only). Validates that the tag matches `[workspace.package].version` in `Cargo.toml`.
- **Documentation**: added `docs/release.md`, added the **Download** section to `README.md`, and updated `CLAUDE.md`.

## Verification results

All checks below ran after the final code/doc edits (with `$env:CMAKE_GENERATOR = 'Visual Studio 17 2022'` locally as noted in `CLAUDE.md`):

- `cargo fmt --all --check`: **pass**
- `cargo clippy --workspace --all-targets -- -D warnings`: **pass** (0 warnings)
- `cargo clippy --target wasm32-unknown-unknown -p scad-syntax -p scad-eval -p scad-customizer -p scad-font -p geometry -p mesh-io -p render -p viewer -p web-viewer -- -D warnings`: **pass** (0 warnings)
- `cargo build --release --target wasm32-unknown-unknown -p web-viewer`: **pass**
- `cargo test --workspace`: **217 passed, 0 failed, 1 ignored** (`live_github_api_handles_no_release_gracefully` in `app` is `#[ignore]` by default to keep offline/CI tests deterministic; `app` 21 passed + 1 ignored, `compat-runner` 16, `geometry` 13, `manifold` 27, `mesh-io` 25, `mesher` 27, `render` 9, `scad-customizer` 7, `scad-eval` 32, `scad-font` 2, `scad-syntax` 31, `scadr` 7)
- `cargo test -p app live_github_api_handles_no_release_gracefully -- --ignored --nocapture`: **1 passed** (live HTTP GET to `https://api.github.com/repos/paulkada-coding/OpenSCAD-Rust/releases/latest` handled HTTP 404 gracefully as `CheckOutcome::NoRelease`)
- `cargo run -p compat-runner` (text): **236/236 passed (100.0%)**
- `cargo run -p compat-runner -- --params`: **17/17 passed (100.0%)**
- `cargo run -p compat-runner -- --geometry`: **103 cases — 42 exact, 60 equivalent, 1 failed** (`lex_scale_vector`, unchanged baseline)
- `cargo build --release -p app -p scadr` + `release.yml` PowerShell steps (`ISCC.exe /DAppVersion=0.1.0`, portable ZIP, `SHA256SUMS.txt`):
  - `out\OpenSCAD-Rust-0.1.0-setup.exe` (10,164,730 bytes)
  - `out\OpenSCAD-Rust-0.1.0-portable.zip` (12,425,025 bytes; contains `OpenSCAD-Rust.exe`, `scadr.exe`, `LICENSE`, `README.md`)
  - `out\SHA256SUMS.txt` generated with lowercase hex SHA-256 lines for both assets
- Local Inno Setup 6.7.3 lifecycle test (`0.1.0` -> running `OpenSCAD-Rust.exe` -> silent `0.1.1` update with `/CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS /RELAUNCH` -> `unins000.exe`):
  - Clean per-user install into `%LOCALAPPDATA%\Programs\OpenSCAD-Rust` (exit 0, Start menu shortcut created)
  - Silent update closed running `0.1.0` process, updated registry `DisplayVersion` to `0.1.1`, and relaunched `OpenSCAD-Rust.exe` (exit 0)
  - Silent uninstall removed the install folder, Start menu shortcut, and uninstall registry entry completely

## Commit-by-commit detail

1. `afb20e9` — `docs: brief for releases, installer and in-app update`
   Committed the uncommitted §3.6 brief in `docs/next-steps.md` before starting implementation.
2. `785e027` — `feat(app): add application icon and Windows executable metadata`
   Added `crates/app/assets/generate_icon.ps1`, generated `icon.png` and `icon.ico`, wired `winresource` via `crates/app/build.rs` (Windows-only), added package description to `crates/app/Cargo.toml`, and set `APP_NAME` (`OpenSCAD-Rust`) + `ViewportBuilder::with_icon` in `crates/app/src/main.rs`.
3. `cabc093` — `feat(installer): add per-user Inno Setup installer script`
   Added `installer/OpenSCAD-Rust.iss` with fixed `AppId` GUID `{C12A00F1-4BAF-4AF5-8AC1-EAFA2BA5E4E1}`, per-user install path, optional desktop icon and `HKCU` `.scad` association, and `/RELAUNCH` `[Run]` support for silent updates.
4. `a923710` — `feat(app): add in-app update check, verified download, and Help menu`
   Added `crates/app/src/update.rs`, `Settings::check_updates_at_startup` in `settings.rs`, and Help menu / notice banner / status-bar progress / About dialog / `AfterUnsaved::InstallUpdate` in `app.rs`, plus unit tests including a local `TcpListener` fake release server.
5. `3b261db` — `ci: add GitHub release workflow for Windows installer and portable zip`
   Added `.github/workflows/release.yml` with tag-vs-`Cargo.toml` version validation, release build, Inno Setup compilation, portable ZIP packaging, `SHA256SUMS.txt` generation, artifact upload (`workflow_dispatch`), and least-privilege `release` job (`v*` tags only).
6. `a62b1f3` — `docs: add release guide, README download section, and CLAUDE.md notes`
   Added `docs/release.md`, Download section in `README.md`, and Decisions / Architecture / Status updates in `CLAUDE.md`.
7. *(this commit)* — `docs: add release-installer review guide`
   Added `docs/release-installer-review.md`.

## Points of attention for review

- **`/FORCECLOSEAPPLICATIONS` in `spawn_silent_installer`**: During local Inno Setup testing, `winit`/`eframe` did not exit within Restart Manager's 5-second timeout on `WM_ENDSESSION` when using `/CLOSEAPPLICATIONS` alone (Inno Setup aborted silently with exit code 5). Passing `/FORCECLOSEAPPLICATIONS` alongside `/CLOSEAPPLICATIONS` (on top of the app already closing itself via `ViewportCommand::Close`) resolved this cleanly.
- **No code signing**: Executables and the installer are unsigned, so Windows SmartScreen will show *"Windows protected your PC"* on first download until signing is added later. This is documented in `README.md` and `docs/release.md`.
- **Single-source product name**: Kept in `APP_NAME` (`crates/app/src/main.rs`), `PRODUCT_NAME` (`crates/app/build.rs`), `#define MyAppName` (`installer/OpenSCAD-Rust.iss`), and `env.APP_NAME` (`.github/workflows/release.yml`). Note `with_app_id("openscad-rust")` in `main.rs` was intentionally preserved so existing `%APPDATA%\openscad-rust\data\app.ron` settings remain intact.
- **`OPENSCAD_RUST_UPDATE_URL`**: Developer-only environment variable in `crates/app/src/update.rs` to point update checks at a local fake release URL during manual testing.

## Not verified locally

- **GitHub Actions execution**: Not triggered on GitHub (pushing, tagging, and creating releases were forbidden by task rules). The YAML structure was checked by inspection and the PowerShell packaging steps were executed locally.
- **Interactive GUI click-through**: The Help menu, About window, notice banner, and status-bar Cancel button were verified by compilation and unit/local-HTTP tests rather than driving live mouse clicks in a desktop window.
- **Linux desktop build**: Only Windows MSVC and `wasm32-unknown-unknown` were built locally (`winresource` in `crates/app/Cargo.toml` and `build.rs` is gated with `cfg(windows)`).

## Claude's review (2026-11-28)

Fixes applied on top of the branch:

- **No `/FORCECLOSEAPPLICATIONS`.** It would kill *any* running copy of the app, including a second
  window with unsaved edits. The app now passes `/WAITPID=<its pid>` and the installer
  (`PrepareToInstall`, `OpenProcess` + `WaitForSingleObject` from kernel32) waits up to 30 s for
  that process to quit before files are replaced. Other copies are only closed politely
  (`/CLOSEAPPLICATIONS`); if one stays open the update stops with exit code 5 and changes nothing.
  Tested locally with Inno Setup 6.7.3: 0.1.0 install → 0.1.1 silent update with `/WAITPID`
  (exit 0, relaunched) → update with another window open (exit 5, window alive, version
  unchanged) → uninstall (folder and registry key removed).
- `OPENSCAD_RUST_UPDATE_URL` is honored only in debug builds.
- Downloaded asset names must be plain file names and download URLs must be HTTPS (plain HTTP
  only in debug builds, for the tests' local server); new unit test.

Known limitation: when another window of the app blocks a silent update, nothing tells the user
(the updating window has already closed); restarting the app shows the update notice again.
