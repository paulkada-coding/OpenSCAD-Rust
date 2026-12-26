//! In-app update check, verified installer download, and silent relaunch.
//!
//! Talks only to the public GitHub Releases API (or `PROMPTSCAD_UPDATE_URL`
//! in debug builds, for developer testing) with a generic `User-Agent`, no tokens, and no
//! telemetry. Self-update runs only when the app is installed via Inno Setup
//! (detected by `unins000.exe` next to the executable); portable or `cargo run`
//! copies offer a link to the release page instead.

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{APP_NAME, APP_VERSION};

/// Repository `<owner>/<name>` used for release checks and About links.
pub const GITHUB_REPO: &str = "paulkada-coding/PromptSCAD";

/// Persistence key in `eframe::Storage`.
pub const STORAGE_KEY: &str = "update_state";

/// Minimum interval between automatic startup checks (24 hours).
pub const CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;

/// Developer-only override pointing to a local fake `releases/latest` JSON URL.
const OVERRIDE_URL_ENV: &str = "PROMPTSCAD_UPDATE_URL";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
const INSTALLER_SUFFIX: &str = "-setup.exe";

pub fn repository_url() -> String {
    format!("https://github.com/{GITHUB_REPO}")
}

fn latest_release_api_url() -> String {
    // Honored only in debug builds: a released app must never be pointed at
    // another update server by an environment variable.
    if cfg!(debug_assertions)
        && let Ok(override_url) = std::env::var(OVERRIDE_URL_ENV)
        && !override_url.trim().is_empty()
    {
        return override_url;
    }
    format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest")
}

/// An asset name that is safe as a file name in the download folder.
fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':', '\0'])
}

/// Downloads must use HTTPS; plain HTTP is accepted only in debug builds
/// (the tests' local fake server).
fn is_allowed_download_url(url: &str) -> bool {
    url.starts_with("https://") || (cfg!(debug_assertions) && url.starts_with("http://"))
}

/// Persisted startup-check timestamps and announced versions (`eframe` storage).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatePersistence {
    pub last_check_unix_secs: Option<u64>,
    pub last_announced_version: Option<String>,
}

impl UpdatePersistence {
    pub fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        storage
            .and_then(|s| eframe::get_value(s, STORAGE_KEY))
            .unwrap_or_default()
    }

    pub fn should_auto_check(&self, now_unix_secs: u64) -> bool {
        self.last_check_unix_secs
            .is_none_or(|last| now_unix_secs.saturating_sub(last) >= CHECK_INTERVAL_SECS)
    }
}

/// Whether the running executable lives in an Inno Setup installation folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    Installed,
    Portable,
}

pub fn detect_install_mode() -> InstallMode {
    let Ok(exe) = std::env::current_exe() else {
        return InstallMode::Portable;
    };
    let Some(dir) = exe.parent() else {
        return InstallMode::Portable;
    };
    if is_installed_dir(dir) {
        InstallMode::Installed
    } else {
        InstallMode::Portable
    }
}

fn is_installed_dir(dir: &Path) -> bool {
    dir.join("unins000.exe").is_file()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetInfo {
    pub name: String,
    pub download_url: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub html_url: String,
    pub setup_asset: Option<AssetInfo>,
    pub checksums_asset: Option<AssetInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    UpdateAvailable(ReleaseInfo),
    UpToDate,
    NoRelease,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckError {
    RateLimited,
    Message(String),
}

impl CheckError {
    pub fn user_message(&self) -> String {
        match self {
            Self::RateLimited => {
                "GitHub rate limit reached — please try checking for updates later.".into()
            }
            Self::Message(msg) => msg.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    size: Option<u64>,
}

/// Strips a leading `v` or `V` and parses semantic version.
pub fn parse_version(tag: &str) -> Result<Version, semver::Error> {
    let trimmed = tag.trim();
    let stripped = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    Version::parse(stripped)
}

/// Returns `true` when `candidate_tag` is strictly newer than `current_version`.
pub fn is_newer_version(current_version: &str, candidate_tag: &str) -> Result<bool, semver::Error> {
    let current = parse_version(current_version)?;
    let candidate = parse_version(candidate_tag)?;
    Ok(candidate > current)
}

/// Parses a GitHub `/releases/latest` JSON payload and picks the installer +
/// checksum assets. Drafts and pre-releases are ignored.
pub fn parse_latest_release_json(json: &str) -> Result<Option<ReleaseInfo>, String> {
    let gh: GitHubRelease =
        serde_json::from_str(json).map_err(|err| format!("Invalid GitHub release JSON: {err}"))?;
    if gh.draft || gh.prerelease {
        return Ok(None);
    }
    let version = parse_version(&gh.tag_name)
        .map_err(|err| format!("Invalid release version '{}': {err}", gh.tag_name))?
        .to_string();

    let setup_prefix = format!("{APP_NAME}-");
    let setup_asset = gh
        .assets
        .iter()
        .find(|a| a.name.starts_with(&setup_prefix) && a.name.ends_with(INSTALLER_SUFFIX))
        .map(|a| AssetInfo {
            name: a.name.clone(),
            download_url: a.browser_download_url.clone(),
            size: a.size,
        });
    let checksums_asset = gh
        .assets
        .iter()
        .find(|a| a.name == CHECKSUMS_ASSET_NAME)
        .map(|a| AssetInfo {
            name: a.name.clone(),
            download_url: a.browser_download_url.clone(),
            size: a.size,
        });

    Ok(Some(ReleaseInfo {
        tag_name: gh.tag_name,
        version,
        html_url: gh.html_url,
        setup_asset,
        checksums_asset,
    }))
}

/// Finds the expected lowercase SHA-256 hex digest for `filename` in a
/// `SHA256SUMS.txt` file (`<hex>  <filename>` lines).
pub fn find_expected_sha256(sums_text: &str, filename: &str) -> Result<Option<String>, String> {
    for (idx, raw_line) in sums_text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((hash_part, rest)) = line.split_once(char::is_whitespace) else {
            return Err(format!("Malformed SHA256SUMS.txt line {}", idx + 1));
        };
        let hash = hash_part.trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("Invalid SHA-256 digest on line {}", idx + 1));
        }
        let entry_name = rest.trim().strip_prefix('*').unwrap_or(rest.trim());
        if entry_name == filename {
            return Ok(Some(hash.to_ascii_lowercase()));
        }
    }
    Ok(None)
}

fn make_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(READ_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .http_status_as_error(false)
        .user_agent(format!("{APP_NAME}/{APP_VERSION}"))
        .build();
    ureq::Agent::new_with_config(config)
}

/// Queries the release API URL and compares the returned tag with `current_version`.
pub fn check_latest_release_at(
    url: &str,
    current_version: &str,
) -> Result<CheckOutcome, CheckError> {
    let agent = make_agent();
    let mut response = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| CheckError::Message(format!("Update check failed: {err}")))?;

    let status = response.status().as_u16();
    match status {
        200 => {}
        404 => return Ok(CheckOutcome::NoRelease),
        403 | 429 => return Err(CheckError::RateLimited),
        _ => {
            return Err(CheckError::Message(format!(
                "Update check returned HTTP {status}"
            )));
        }
    }

    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|err| CheckError::Message(format!("Failed to read release response: {err}")))?;

    let Some(release) = parse_latest_release_json(&body).map_err(CheckError::Message)? else {
        return Ok(CheckOutcome::NoRelease);
    };

    let newer = is_newer_version(current_version, &release.tag_name)
        .map_err(|err| CheckError::Message(format!("Version comparison failed: {err}")))?;

    if newer {
        Ok(CheckOutcome::UpdateAvailable(release))
    } else {
        Ok(CheckOutcome::UpToDate)
    }
}

/// Shared progress counters for a running installer download.
pub struct DownloadProgress {
    pub downloaded: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

impl DownloadProgress {
    fn new(expected_size: Option<u64>) -> Self {
        Self {
            downloaded: AtomicU64::new(0),
            total: AtomicU64::new(expected_size.unwrap_or(0)),
            cancel: AtomicBool::new(false),
        }
    }

    pub fn snapshot(&self) -> (u64, u64) {
        (
            self.downloaded.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOutcome {
    /// Verified installer ready to execute; caller owns the temp folder.
    Ready {
        installer_path: PathBuf,
        temp_dir: PathBuf,
    },
    Cancelled,
    Error(String),
}

/// Downloads `SHA256SUMS.txt` and the setup executable into a fresh temp
/// directory, verifies the SHA-256 checksum, and removes the temp directory on
/// any failure or cancellation.
pub fn download_and_verify_release(
    release: &ReleaseInfo,
    progress: &DownloadProgress,
    on_progress: impl Fn(),
) -> DownloadOutcome {
    let Some(setup) = &release.setup_asset else {
        return DownloadOutcome::Error(
            "Release does not include a Windows installer asset.".into(),
        );
    };
    let Some(checksums) = &release.checksums_asset else {
        return DownloadOutcome::Error(format!(
            "Release does not include {CHECKSUMS_ASSET_NAME}; refusing unverified download."
        ));
    };
    if !is_safe_asset_name(&setup.name) {
        return DownloadOutcome::Error(format!("Invalid installer name '{}'.", setup.name));
    }
    if !is_allowed_download_url(&setup.download_url)
        || !is_allowed_download_url(&checksums.download_url)
    {
        return DownloadOutcome::Error("Refusing to download the update without HTTPS.".into());
    }

    let temp_dir = match create_fresh_temp_dir() {
        Ok(dir) => dir,
        Err(err) => {
            return DownloadOutcome::Error(format!("Cannot create temporary update folder: {err}"));
        }
    };

    let result = download_and_verify_into(&temp_dir, setup, checksums, progress, on_progress);
    match result {
        Ok(installer_path) => DownloadOutcome::Ready {
            installer_path,
            temp_dir,
        },
        Err(DownloadInnerError::Cancelled) => {
            let _ = fs::remove_dir_all(&temp_dir);
            DownloadOutcome::Cancelled
        }
        Err(DownloadInnerError::Failed(msg)) => {
            let _ = fs::remove_dir_all(&temp_dir);
            DownloadOutcome::Error(msg)
        }
    }
}

enum DownloadInnerError {
    Cancelled,
    Failed(String),
}

fn download_and_verify_into(
    temp_dir: &Path,
    setup: &AssetInfo,
    checksums: &AssetInfo,
    progress: &DownloadProgress,
    on_progress: impl Fn(),
) -> Result<PathBuf, DownloadInnerError> {
    if progress.cancel.load(Ordering::Relaxed) {
        return Err(DownloadInnerError::Cancelled);
    }

    let agent = make_agent();

    // Fetch and parse SHA256SUMS.txt first so a missing entry fails before downloading the exe.
    let mut sum_resp = agent.get(&checksums.download_url).call().map_err(|err| {
        DownloadInnerError::Failed(format!("Failed to download checksums: {err}"))
    })?;
    let sum_status = sum_resp.status().as_u16();
    if sum_status == 403 || sum_status == 429 {
        return Err(DownloadInnerError::Failed(
            CheckError::RateLimited.user_message(),
        ));
    }
    if sum_status != 200 {
        return Err(DownloadInnerError::Failed(format!(
            "Downloading {CHECKSUMS_ASSET_NAME} returned HTTP {sum_status}"
        )));
    }
    let sums_text = sum_resp
        .body_mut()
        .read_to_string()
        .map_err(|err| DownloadInnerError::Failed(format!("Failed to read checksums: {err}")))?;

    let expected_hash = find_expected_sha256(&sums_text, &setup.name)
        .map_err(DownloadInnerError::Failed)?
        .ok_or_else(|| {
            DownloadInnerError::Failed(format!(
                "{CHECKSUMS_ASSET_NAME} has no entry for {}; refusing unverified installer.",
                setup.name
            ))
        })?;

    if progress.cancel.load(Ordering::Relaxed) {
        return Err(DownloadInnerError::Cancelled);
    }

    // Download the installer while streaming into Sha256 and disk.
    let mut exe_resp = agent
        .get(&setup.download_url)
        .call()
        .map_err(|err| DownloadInnerError::Failed(format!("Download failed: {err}")))?;
    let exe_status = exe_resp.status().as_u16();
    if exe_status == 403 || exe_status == 429 {
        return Err(DownloadInnerError::Failed(
            CheckError::RateLimited.user_message(),
        ));
    }
    if exe_status != 200 {
        return Err(DownloadInnerError::Failed(format!(
            "Installer download returned HTTP {exe_status}"
        )));
    }

    let header_len = exe_resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    if let Some(len) = header_len.or(setup.size) {
        progress.total.store(len, Ordering::Relaxed);
    }

    let installer_path = temp_dir.join(&setup.name);
    let file = File::create(&installer_path).map_err(|err| {
        DownloadInnerError::Failed(format!("Cannot create {}: {err}", installer_path.display()))
    })?;
    let mut writer = BufWriter::new(file);
    let mut reader = exe_resp.body_mut().as_reader();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];

    loop {
        if progress.cancel.load(Ordering::Relaxed) {
            return Err(DownloadInnerError::Cancelled);
        }
        let read = reader
            .read(&mut buf)
            .map_err(|err| DownloadInnerError::Failed(format!("Download interrupted: {err}")))?;
        if read == 0 {
            break;
        }
        writer
            .write_all(&buf[..read])
            .map_err(|err| DownloadInnerError::Failed(format!("Disk write error: {err}")))?;
        hasher.update(&buf[..read]);
        progress
            .downloaded
            .fetch_add(read as u64, Ordering::Relaxed);
        on_progress();
    }

    writer
        .flush()
        .map_err(|err| DownloadInnerError::Failed(format!("Disk flush error: {err}")))?;
    drop(writer);

    let actual_hash = format_sha256_hex(&hasher.finalize());
    if actual_hash != expected_hash {
        return Err(DownloadInnerError::Failed(format!(
            "Checksum mismatch for {} (expected {}, got {}); downloaded file deleted.",
            setup.name, expected_hash, actual_hash
        )));
    }

    Ok(installer_path)
}

fn format_sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn create_fresh_temp_dir() -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    for attempt in 0..16u32 {
        let candidate = base.join(format!("promptscad-update-{pid}-{nanos}-{attempt}"));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate unique temp folder",
    ))
}

/// Launches the verified Inno Setup installer silently with `/RELAUNCH` so it
/// upgrades in place and restarts `PromptSCAD.exe`. `/WAITPID` makes the
/// installer wait for this process to quit (the caller closes the app right
/// after). No `/FORCECLOSEAPPLICATIONS`: another open window of the app may
/// hold unsaved work, so the update fails rather than killing it.
pub fn spawn_silent_installer(installer_path: &Path) -> std::io::Result<()> {
    Command::new(installer_path)
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/CLOSEAPPLICATIONS",
            "/RELAUNCH",
        ])
        .arg(format!("/WAITPID={}", std::process::id()))
        .spawn()?;
    Ok(())
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// ------------------------------------------------------------------ UI manager

struct CheckJob {
    manual: bool,
    rx: Receiver<Result<CheckOutcome, CheckError>>,
}

struct DownloadJob {
    version: String,
    progress: Arc<DownloadProgress>,
    rx: Receiver<DownloadOutcome>,
}

/// Events surfaced to `ViewerApp` each frame.
pub enum UpdateEvent {
    None,
    StatusInfo(String),
    StatusError(String),
    /// Download finished and SHA-256 matched; caller should handle unsaved
    /// changes and launch the installer before exiting.
    ReadyToInstall {
        installer_path: PathBuf,
        temp_dir: PathBuf,
    },
}

/// Coordinates background update checks, downloads, notice state, and persistence.
pub struct UpdateManager {
    persistence: UpdatePersistence,
    install_mode: InstallMode,
    checking: Option<CheckJob>,
    downloading: Option<DownloadJob>,
    available: Option<ReleaseInfo>,
    notice_dismissed: bool,
}

impl UpdateManager {
    pub fn new(persistence: UpdatePersistence) -> Self {
        Self {
            persistence,
            install_mode: detect_install_mode(),
            checking: None,
            downloading: None,
            available: None,
            notice_dismissed: false,
        }
    }

    pub fn persistence(&self) -> &UpdatePersistence {
        &self.persistence
    }

    pub fn is_checking(&self) -> bool {
        self.checking.is_some()
    }

    pub fn is_downloading(&self) -> bool {
        self.downloading.is_some()
    }

    pub fn available_release(&self) -> Option<&ReleaseInfo> {
        self.available.as_ref()
    }

    pub fn install_mode(&self) -> InstallMode {
        self.install_mode
    }

    /// Starts a silent startup check if enabled and 24 h have elapsed since the last check.
    pub fn maybe_start_startup_check(&mut self, ctx: &egui::Context) {
        if self.persistence.should_auto_check(now_unix_secs()) {
            self.start_check(ctx, false);
        }
    }

    /// Starts a manual check (from Help → Check for updates…).
    pub fn start_manual_check(&mut self, ctx: &egui::Context) {
        if self.checking.is_some() || self.downloading.is_some() {
            return;
        }
        self.notice_dismissed = false;
        self.start_check(ctx, true);
    }

    fn start_check(&mut self, ctx: &egui::Context, manual: bool) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let url = latest_release_api_url();
        std::thread::spawn(move || {
            let result = check_latest_release_at(&url, APP_VERSION);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.checking = Some(CheckJob { manual, rx });
    }

    /// Begins downloading and verifying the currently available release installer.
    pub fn start_download(&mut self, ctx: &egui::Context) {
        if self.downloading.is_some() {
            return;
        }
        let Some(release) = self.available.clone() else {
            return;
        };
        let progress = Arc::new(DownloadProgress::new(
            release.setup_asset.as_ref().and_then(|a| a.size),
        ));
        let bg_progress = Arc::clone(&progress);
        let (tx, rx) = mpsc::channel();
        let bg_ctx = ctx.clone();
        let version = release.version.clone();
        std::thread::spawn(move || {
            let outcome = download_and_verify_release(&release, &bg_progress, || {
                bg_ctx.request_repaint();
            });
            let _ = tx.send(outcome);
            bg_ctx.request_repaint();
        });
        self.downloading = Some(DownloadJob {
            version,
            progress,
            rx,
        });
    }

    pub fn cancel_download(&self) {
        if let Some(job) = &self.downloading {
            job.progress.request_cancel();
        }
    }

    /// Progress string for the status bar while downloading an update.
    pub fn download_status_text(&self) -> Option<String> {
        let job = self.downloading.as_ref()?;
        let (done, total) = job.progress.snapshot();
        let done_mb = done as f64 / (1024.0 * 1024.0);
        if total > 0 {
            let pct = ((done as f64 / total as f64) * 100.0).min(100.0);
            let total_mb = total as f64 / (1024.0 * 1024.0);
            Some(format!(
                "Downloading v{}… {pct:.0}% ({done_mb:.1} / {total_mb:.1} MB)",
                job.version
            ))
        } else {
            Some(format!("Downloading v{}… {done_mb:.1} MB", job.version))
        }
    }

    /// Non-blocking notice banner state, if an update should be shown.
    pub fn notice_release(&self) -> Option<&ReleaseInfo> {
        if self.notice_dismissed || self.downloading.is_some() {
            return None;
        }
        self.available.as_ref()
    }

    pub fn dismiss_notice(&mut self) {
        self.notice_dismissed = true;
    }

    /// Polls background check and download threads.
    pub fn poll(&mut self) -> UpdateEvent {
        if let Some(job) = &self.checking {
            match job.rx.try_recv() {
                Ok(result) => {
                    let manual = job.manual;
                    self.checking = None;
                    return self.finish_check(result, manual);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.checking = None;
                }
            }
        }

        if let Some(job) = &self.downloading {
            match job.rx.try_recv() {
                Ok(outcome) => {
                    self.downloading = None;
                    return match outcome {
                        DownloadOutcome::Ready {
                            installer_path,
                            temp_dir,
                        } => UpdateEvent::ReadyToInstall {
                            installer_path,
                            temp_dir,
                        },
                        DownloadOutcome::Cancelled => {
                            UpdateEvent::StatusInfo("Update download cancelled.".into())
                        }
                        DownloadOutcome::Error(msg) => UpdateEvent::StatusError(msg),
                    };
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.downloading = None;
                    return UpdateEvent::StatusError("Update download interrupted.".into());
                }
            }
        }

        UpdateEvent::None
    }

    fn finish_check(
        &mut self,
        result: Result<CheckOutcome, CheckError>,
        manual: bool,
    ) -> UpdateEvent {
        match result {
            Ok(CheckOutcome::UpdateAvailable(release)) => {
                self.persistence.last_check_unix_secs = Some(now_unix_secs());
                let already_announced = self.persistence.last_announced_version.as_deref()
                    == Some(release.version.as_str());
                let version = release.version.clone();
                self.available = Some(release);
                if manual || !already_announced {
                    self.persistence.last_announced_version = Some(version.clone());
                    self.notice_dismissed = false;
                } else {
                    // Startup check saw the same version that was already announced earlier.
                    self.notice_dismissed = true;
                }
                if manual {
                    UpdateEvent::StatusInfo(format!("Update available: v{version}"))
                } else {
                    UpdateEvent::None
                }
            }
            Ok(CheckOutcome::UpToDate) => {
                self.persistence.last_check_unix_secs = Some(now_unix_secs());
                self.available = None;
                if manual {
                    UpdateEvent::StatusInfo(format!("{APP_NAME} v{APP_VERSION} is up to date."))
                } else {
                    UpdateEvent::None
                }
            }
            Ok(CheckOutcome::NoRelease) => {
                self.persistence.last_check_unix_secs = Some(now_unix_secs());
                self.available = None;
                if manual {
                    UpdateEvent::StatusInfo(format!(
                        "No published releases found yet (current: v{APP_VERSION})."
                    ))
                } else {
                    UpdateEvent::None
                }
            }
            Err(err) => {
                let msg = err.user_message();
                if manual {
                    UpdateEvent::StatusError(msg)
                } else {
                    log::info!("Startup update check skipped: {msg}");
                    UpdateEvent::None
                }
            }
        }
    }
}

/// Removes a temporary update directory cleanly when the user cancels installing.
pub fn cleanup_temp_dir(dir: &Path) {
    if let Err(err) = fs::remove_dir_all(dir) {
        log::warn!(
            "Cannot remove temporary update folder {}: {err}",
            dir.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    const SAMPLE_RELEASE_JSON: &str = r#"{
        "tag_name": "v0.2.0",
        "draft": false,
        "prerelease": false,
        "html_url": "https://github.com/paulkada-coding/PromptSCAD/releases/tag/v0.2.0",
        "assets": [
            {
                "name": "OpenSCAD-Rust-0.2.0-setup.exe",
                "browser_download_url": "https://example.test/old-name-setup.exe",
                "size": 98765
            },
            {
                "name": "PromptSCAD-0.2.0-portable.zip",
                "browser_download_url": "https://example.test/portable.zip",
                "size": 12345
            },
            {
                "name": "PromptSCAD-0.2.0-setup.exe",
                "browser_download_url": "https://example.test/setup.exe",
                "size": 98765
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://example.test/SHA256SUMS.txt",
                "size": 256
            }
        ]
    }"#;

    #[test]
    fn version_comparison_handles_tags_and_prereleases() {
        assert!(is_newer_version("0.1.0", "v0.2.0").unwrap());
        assert!(is_newer_version("0.1.0", "V0.1.1").unwrap());
        assert!(!is_newer_version("0.1.0", "v0.1.0").unwrap());
        assert!(!is_newer_version("0.2.0", "v0.1.9").unwrap());

        // Pre-release tags are ordered below the final release in semver.
        assert!(is_newer_version("0.2.0-beta.1", "v0.2.0").unwrap());
        assert!(!is_newer_version("0.2.0", "v0.2.0-beta.1").unwrap());
        assert!(is_newer_version("0.2.0-alpha.1", "v0.2.0-beta.1").unwrap());
        assert!(is_newer_version("0.1.0", "v0.2.0-beta.1").unwrap());

        assert!(is_newer_version("0.1.0", "not-a-version").is_err());
    }

    #[test]
    fn parses_release_json_and_picks_setup_and_checksums() {
        let release = parse_latest_release_json(SAMPLE_RELEASE_JSON)
            .unwrap()
            .expect("published release should be accepted");
        assert_eq!(release.tag_name, "v0.2.0");
        assert_eq!(release.version, "0.2.0");
        assert_eq!(
            release.setup_asset.as_ref().map(|a| a.name.as_str()),
            Some("PromptSCAD-0.2.0-setup.exe")
        );
        assert_eq!(
            release.checksums_asset.as_ref().map(|a| a.name.as_str()),
            Some("SHA256SUMS.txt")
        );
    }

    #[test]
    fn ignores_draft_and_prerelease_entries() {
        let draft = SAMPLE_RELEASE_JSON.replace("\"draft\": false", "\"draft\": true");
        assert_eq!(parse_latest_release_json(&draft).unwrap(), None);

        let pre = SAMPLE_RELEASE_JSON.replace("\"prerelease\": false", "\"prerelease\": true");
        assert_eq!(parse_latest_release_json(&pre).unwrap(), None);
    }

    #[test]
    fn parses_sha256sums_formats() {
        let sums = "\
# comment\r\n\
AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA  PromptSCAD-0.2.0-setup.exe\r\n\
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb *PromptSCAD-0.2.0-portable.zip\n";

        assert_eq!(
            find_expected_sha256(sums, "PromptSCAD-0.2.0-setup.exe").unwrap(),
            Some("a".repeat(64))
        );
        assert_eq!(
            find_expected_sha256(sums, "PromptSCAD-0.2.0-portable.zip").unwrap(),
            Some("b".repeat(64))
        );
        assert_eq!(find_expected_sha256(sums, "missing.exe").unwrap(), None);
        assert!(find_expected_sha256("short  PromptSCAD-0.2.0-setup.exe", "x").is_err());
    }

    #[test]
    fn install_mode_checks_uninstaller_presence() {
        let dir = create_fresh_temp_dir().unwrap();
        assert!(!is_installed_dir(&dir));
        File::create(dir.join("unins000.exe")).unwrap();
        assert!(is_installed_dir(&dir));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_unsafe_asset_names_and_urls() {
        assert!(is_safe_asset_name("PromptSCAD-0.2.0-setup.exe"));
        for bad in ["", "..", "..\\evil.exe", "a/b.exe", "C:evil.exe"] {
            assert!(!is_safe_asset_name(bad), "{bad:?}");
        }
        assert!(is_allowed_download_url(
            "https://github.com/x/releases/download/v1/a.exe"
        ));
        assert!(!is_allowed_download_url("ftp://example.com/a.exe"));
        assert!(!is_allowed_download_url("file:///C:/a.exe"));
    }

    #[test]
    fn persistence_check_interval_is_24_hours() {
        let mut p = UpdatePersistence::default();
        assert!(p.should_auto_check(1_000));
        p.last_check_unix_secs = Some(1_000);
        assert!(!p.should_auto_check(1_000 + CHECK_INTERVAL_SECS - 1));
        assert!(p.should_auto_check(1_000 + CHECK_INTERVAL_SECS));
    }

    fn spawn_http_server(
        routes: Vec<(&'static str, u16, Vec<u8>)>,
        max_requests: usize,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            for _ in 0..max_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(&stream);
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    break;
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                loop {
                    let mut hdr = String::new();
                    if reader.read_line(&mut hdr).is_err() || hdr.trim().is_empty() {
                        break;
                    }
                }
                let (status, body) = routes
                    .iter()
                    .find(|(p, _, _)| *p == path)
                    .map(|(_, s, b)| (*s, b.as_slice()))
                    .unwrap_or((404, b"not found"));
                let reason = match status {
                    200 => "OK",
                    403 => "Forbidden",
                    429 => "Too Many Requests",
                    _ => "Not Found",
                };
                let header = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn check_handles_no_release_404_and_rate_limit() {
        let (base, h1) = spawn_http_server(vec![], 1);
        assert_eq!(
            check_latest_release_at(&format!("{base}/releases/latest"), "0.1.0"),
            Ok(CheckOutcome::NoRelease)
        );
        h1.join().unwrap();

        let (base, h2) =
            spawn_http_server(vec![("/releases/latest", 429, b"slow down".to_vec())], 1);
        assert_eq!(
            check_latest_release_at(&format!("{base}/releases/latest"), "0.1.0"),
            Err(CheckError::RateLimited)
        );
        h2.join().unwrap();
    }

    #[test]
    fn local_fake_release_verifies_checksum_and_deletes_on_mismatch() {
        let payload = b"fake-installer-binary-payload-v0.2.0".to_vec();
        let valid_hash = format_sha256_hex(&Sha256::digest(&payload));
        let valid_sums = format!("{valid_hash}  PromptSCAD-0.2.0-setup.exe\n");

        let (base, server) = spawn_http_server(
            vec![
                (
                    "/releases/latest",
                    200,
                    format!(
                        r#"{{
                            "tag_name": "v0.2.0",
                            "draft": false,
                            "prerelease": false,
                            "html_url": "http://127.0.0.1/releases/v0.2.0",
                            "assets": [
                                {{
                                    "name": "PromptSCAD-0.2.0-setup.exe",
                                    "browser_download_url": "PLACEHOLDER/setup.exe",
                                    "size": {}
                                }},
                                {{
                                    "name": "SHA256SUMS.txt",
                                    "browser_download_url": "PLACEHOLDER/SHA256SUMS.txt",
                                    "size": {}
                                }}
                            ]
                        }}"#,
                        payload.len(),
                        valid_sums.len()
                    )
                    .into_bytes(),
                ),
                ("/SHA256SUMS.txt", 200, valid_sums.into_bytes()),
                ("/setup.exe", 200, payload.clone()),
            ],
            3,
        );

        let CheckOutcome::UpdateAvailable(mut release) =
            check_latest_release_at(&format!("{base}/releases/latest"), "0.1.0").unwrap()
        else {
            panic!("expected UpdateAvailable");
        };
        release.setup_asset.as_mut().unwrap().download_url = format!("{base}/setup.exe");
        release.checksums_asset.as_mut().unwrap().download_url = format!("{base}/SHA256SUMS.txt");

        let progress = DownloadProgress::new(Some(payload.len() as u64));
        let outcome = download_and_verify_release(&release, &progress, || {});
        server.join().unwrap();

        let DownloadOutcome::Ready {
            installer_path,
            temp_dir,
        } = outcome
        else {
            panic!("expected Ready, got {outcome:?}");
        };
        assert_eq!(fs::read(&installer_path).unwrap(), payload);
        cleanup_temp_dir(&temp_dir);

        // Now serve a mismatched checksum and verify the download is rejected and deleted.
        let bad_sums = format!("{}  PromptSCAD-0.2.0-setup.exe\n", "0".repeat(64));
        let (bad_base, bad_server) = spawn_http_server(
            vec![
                ("/SHA256SUMS.txt", 200, bad_sums.into_bytes()),
                ("/setup.exe", 200, payload),
            ],
            2,
        );
        release.setup_asset.as_mut().unwrap().download_url = format!("{bad_base}/setup.exe");
        release.checksums_asset.as_mut().unwrap().download_url =
            format!("{bad_base}/SHA256SUMS.txt");

        let bad_progress = DownloadProgress::new(None);
        let bad_outcome = download_and_verify_release(&release, &bad_progress, || {});
        bad_server.join().unwrap();

        match bad_outcome {
            DownloadOutcome::Error(msg) => assert!(msg.contains("Checksum mismatch"), "{msg}"),
            other => panic!("expected Error on mismatch, got {other:?}"),
        }
    }

    #[test]
    #[ignore = "exercises the live GitHub API over the network"]
    fn live_github_api_handles_no_release_gracefully() {
        let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
        let outcome = check_latest_release_at(&url, APP_VERSION).unwrap();
        assert!(
            matches!(
                outcome,
                CheckOutcome::NoRelease | CheckOutcome::UpToDate | CheckOutcome::UpdateAvailable(_)
            ),
            "unexpected outcome: {outcome:?}"
        );
    }
}
