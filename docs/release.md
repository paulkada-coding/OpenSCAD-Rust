# Releasing PromptSCAD

This guide covers building the Windows installer locally, testing releases without publishing, and cutting a release on GitHub.

## Cutting a release

1. Update `[workspace.package].version` in the root [Cargo.toml](../Cargo.toml) (for example `0.2.0` or `0.2.0-beta.1`) and verify `Cargo.lock` updates if needed (`cargo check --workspace`).
2. Commit the version bump on `main`.
3. Create and push an annotated or lightweight tag matching `v<version>`:
   ```powershell
   git tag v0.2.0
   git push origin main --tags
   ```
4. The [Release workflow](../.github/workflows/release.yml) runs on `windows-latest`:
   - Verifies that the tag (without the leading `v`) equals `[workspace.package].version` in `Cargo.toml` and fails immediately on mismatch.
   - Builds `app` and `scadr` in release mode (`cargo build --release -p app -p scadr`).
   - Ensures Inno Setup 6 is available (installs it via Chocolatey if missing) and compiles [installer/PromptSCAD.iss](../installer/PromptSCAD.iss) with `/DAppVersion=<version>` into `PromptSCAD-<version>-setup.exe`.
   - Packages `PromptSCAD.exe`, `scadr.exe`, `LICENSE`, and `README.md` into `PromptSCAD-<version>-portable.zip`.
   - Copies the installer to `OpenSCAD-Rust-<version>-setup.exe`: up to version 0.4.0 the app had that name, and those versions only update from
     a file called so. Without the copy they would stop updating.
   - Writes lowercase SHA-256 digests for the three files into `SHA256SUMS.txt`.
   - Uploads all the assets to a GitHub Release with auto-generated release notes (versions containing `-` such as `v0.2.0-beta.1` are marked as pre-releases; the `latest` GitHub endpoint and in-app updater skip pre-releases).

## Dry-run with `workflow_dispatch`

To test the full CI release build without creating a GitHub Release or pushing a tag:

1. Open **Actions → Release → Run workflow** in GitHub (or trigger `workflow_dispatch` on the target branch).
2. The `build` job produces `PromptSCAD-<version>-setup.exe`, `PromptSCAD-<version>-portable.zip`, and `SHA256SUMS.txt` and uploads them as the `release-assets` workflow artifact.
3. The `release` job is skipped unless the run was triggered by a `v*` tag push.

## Building the installer locally (Windows)

1. Install Inno Setup 6 for the current user (no administrator rights required):
   ```powershell
   winget install JRSoftware.InnoSetup --scope user
   ```
2. Build the release executables (set `CMAKE_GENERATOR` if Visual Studio 2026 is also installed alongside Build Tools 2022):
   ```powershell
   $env:CMAKE_GENERATOR = 'Visual Studio 17 2022'
   cargo build --release -p app -p scadr
   ```
3. Compile the installer into `out\`:
   ```powershell
   & "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" /DAppVersion=0.1.0 installer\PromptSCAD.iss
   ```
   This produces `out\PromptSCAD-0.1.0-setup.exe`. The installer installs per user under `%LOCALAPPDATA%\Programs\PromptSCAD` (`PrivilegesRequired=lowest`) and supports silent in-app updates with `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /RELAUNCH /WAITPID=<pid>`: the installer waits for the updating app to quit, and never force-closes other open windows of the app (they may hold unsaved work; the update then stops without changing anything).

## Windows SmartScreen (unsigned binaries)

The executables and installer are **not code-signed** yet. On the first launch of a downloaded installer or portable executable, Windows SmartScreen may display *"Windows protected your PC"*: choose **More info → Run anyway**. Adding Authenticode signing is a future option once a signing certificate is configured.

## Developer-only update testing (`PROMPTSCAD_UPDATE_URL`)

The in-app updater (`crates/app/src/update.rs`) queries `https://api.github.com/repos/paulkada-coding/PromptSCAD/releases/latest`. For local end-to-end testing against a fake release server without hitting GitHub, developers can set the `PROMPTSCAD_UPDATE_URL` environment variable to a local HTTP URL serving a GitHub-style `releases/latest` JSON payload (pointing at a local `-setup.exe` and `SHA256SUMS.txt`). The variable is honored only in debug builds (release builds always use GitHub, and require HTTPS downloads).
