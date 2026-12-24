//! Free auto-update checks against public GitHub Releases.
//!
//! The release metadata endpoint is the unauthenticated GitHub REST API and
//! downloads come only from `https://github.com/beyhano/notes/releases/download/`.
//! Everything is bounded: short request timeouts, a small API body cap, a
//! maximum download size enforced while streaming, an optional SHA-256 digest
//! from the release asset metadata, and executable magic checks. Installing an
//! update never invokes a shell: Linux AppImages replace themselves atomically
//! when running from an AppImage, and Windows runs the downloaded Inno Setup
//! installer silently.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::error::{CoreError, Result};

/// GitHub repository that hosts Notes releases.
pub const UPDATE_REPO: &str = "beyhano/notes";
/// Public latest-release metadata endpoint (unauthenticated).
pub const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/beyhano/notes/releases/latest";
/// Prefix every update asset download URL must match.
pub const RELEASES_DOWNLOAD_PREFIX: &str = "https://github.com/beyhano/notes/releases/download/";
/// Maximum bytes accepted from the release metadata endpoint.
pub const MAX_API_RESPONSE_BYTES: u64 = 1024 * 1024;
/// Maximum bytes accepted for any downloaded update asset.
pub const MAX_UPDATE_BYTES: u64 = 250 * 1024 * 1024;
/// Maximum characters retained in user-facing update error messages.
pub const MAX_ERROR_CHARS: usize = 300;
/// Maximum characters retained from release notes.
pub const MAX_RELEASE_NOTES_CHARS: usize = 4000;
/// Overall timeout for the startup/manual release check.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(12);
/// Connection timeout for update downloads.
pub const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Per-read/response timeout for update downloads.
pub const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Overall timeout for a full update download.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(900);

const MAX_REDIRECTS: u32 = 5;
const DOWNLOAD_BUFFER_BYTES: usize = 64 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Platform family used to pick and verify a release asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePlatform {
    Linux,
    Windows,
    Other,
}

/// The release asset metadata needed to download and verify an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

/// A newer release discovered on GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub version: String,
    pub tag: String,
    pub release_url: String,
    pub asset: Option<UpdateAsset>,
    pub notes: Option<String>,
}

/// Outcome of attempting to install an available update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// Linux AppImage replaced itself atomically; restart to run the new version.
    RestartRequired { version: String },
    /// The update was downloaded for manual installation.
    Downloaded { path: PathBuf, version: String },
    /// The Windows installer was started; the app should quit now.
    InstallerStarted { version: String },
}

#[derive(Debug, Deserialize)]
struct ReleaseResponse {
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<AssetResponse>,
}

#[derive(Debug, Deserialize)]
struct AssetResponse {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    browser_download_url: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedVersion {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PrereleaseId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrereleaseId {
    Numeric(u64),
    Alpha(String),
}

/// Returns the platform family of the currently compiled target.
pub const fn current_platform() -> UpdatePlatform {
    if cfg!(target_os = "linux") {
        UpdatePlatform::Linux
    } else if cfg!(target_os = "windows") {
        UpdatePlatform::Windows
    } else {
        UpdatePlatform::Other
    }
}

/// Builds the `User-Agent` value for update HTTP requests.
pub fn update_user_agent(version: &str) -> String {
    format!("notes/{version}")
}

/// Truncates and flattens text for bounded user-facing error messages.
fn bounded_text(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let cleaned: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

fn http_error_text(context: &str, err: ureq::Error) -> String {
    let detail = match err {
        ureq::Error::StatusCode(code) => format!("HTTP {code}"),
        ureq::Error::Timeout(_) => "request timed out".to_string(),
        ureq::Error::HostNotFound => "host not found".to_string(),
        ureq::Error::TooManyRedirects => "too many redirects".to_string(),
        ureq::Error::RedirectFailed => "redirect failed".to_string(),
        ureq::Error::BodyExceedsLimit(limit) => format!("response exceeded {limit} bytes"),
        ureq::Error::Io(err) => format!("network error: {err}"),
        ureq::Error::Tls(message) => format!("TLS error: {message}"),
        other => other.to_string(),
    };
    bounded_text(&format!("{context}: {detail}"), MAX_ERROR_CHARS)
}

fn build_http_agent(
    user_agent: &str,
    connect: Duration,
    read: Duration,
    overall: Duration,
) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .user_agent(user_agent)
        .timeout_connect(Some(connect))
        .timeout_recv_response(Some(read))
        .timeout_per_read(Some(read))
        .timeout_global(Some(overall))
        .max_redirects(MAX_REDIRECTS)
        .http_status_as_error(true)
        .build();
    ureq::Agent::new_with_config(config)
}

/// Parses a GitHub asset `digest` field of the form `sha256:<hex>`.
pub fn parse_sha256_digest(digest: &str) -> Option<String> {
    let hex = digest.trim().strip_prefix("sha256:")?;
    if hex.is_empty() || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(hex.to_ascii_lowercase())
}

fn parse_numeric_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

fn parse_version(input: &str) -> Option<ParsedVersion> {
    let trimmed = input.trim();
    let trimmed = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if trimmed.is_empty() {
        return None;
    }
    let before_build = match trimmed.split_once('+') {
        Some((core, build)) => {
            if build.is_empty() {
                return None;
            }
            core
        }
        None => trimmed,
    };
    let (core, prerelease_text) = match before_build.split_once('-') {
        Some((core, prerelease)) => (core, Some(prerelease)),
        None => (before_build, None),
    };
    let mut parts = core.split('.');
    let major = parse_numeric_part(parts.next()?)?;
    let minor = parse_numeric_part(parts.next()?)?;
    let patch = parse_numeric_part(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    let prerelease = match prerelease_text {
        None => Vec::new(),
        Some(text) => {
            if text.is_empty() {
                return None;
            }
            let mut identifiers = Vec::new();
            for identifier in text.split('.') {
                if identifier.is_empty()
                    || !identifier
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                {
                    return None;
                }
                if identifier.bytes().all(|byte| byte.is_ascii_digit()) {
                    identifiers.push(PrereleaseId::Numeric(identifier.parse::<u64>().ok()?));
                } else {
                    identifiers.push(PrereleaseId::Alpha(identifier.to_string()));
                }
            }
            identifiers
        }
    };
    Some(ParsedVersion {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn compare_prerelease(left: &[PrereleaseId], right: &[PrereleaseId]) -> Ordering {
    match (left.is_empty(), right.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    for (left_id, right_id) in left.iter().zip(right) {
        let ordering = match (left_id, right_id) {
            (PrereleaseId::Numeric(left), PrereleaseId::Numeric(right)) => left.cmp(right),
            (PrereleaseId::Numeric(_), PrereleaseId::Alpha(_)) => Ordering::Less,
            (PrereleaseId::Alpha(_), PrereleaseId::Numeric(_)) => Ordering::Greater,
            (PrereleaseId::Alpha(left), PrereleaseId::Alpha(right)) => left.cmp(right),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

fn compare_versions(left: &ParsedVersion, right: &ParsedVersion) -> Ordering {
    (left.major, left.minor, left.patch)
        .cmp(&(right.major, right.minor, right.patch))
        .then_with(|| compare_prerelease(&left.prerelease, &right.prerelease))
}

/// Returns whether `latest` is a newer semantic version than `current`.
///
/// Both inputs may have a leading `v`; build metadata after `+` is ignored.
/// Returns `None` when either version is invalid.
pub fn is_newer_version(current: &str, latest: &str) -> Option<bool> {
    let current = parse_version(current)?;
    let latest = parse_version(latest)?;
    Some(compare_versions(&latest, &current) == Ordering::Greater)
}

/// Validates a release tag and normalizes it by removing the leading `v`.
pub fn normalize_version(tag: &str) -> Option<String> {
    let tag = tag.trim();
    let version = tag.strip_prefix('v')?;
    if version.is_empty() || version.len() > 64 {
        return None;
    }
    if !version
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
    {
        return None;
    }
    parse_version(version)?;
    Some(version.to_string())
}

fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains("..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Restricts an asset name to a single safe path component.
pub fn sanitize_asset_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if !is_safe_asset_name(trimmed) {
        return None;
    }
    Some(trimmed.to_string())
}

fn url_segment_safe(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 256
        && segment.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'%' | b'+')
        })
}

/// Verifies that an asset URL is a GitHub release download URL for this repo.
pub fn validate_asset_url(url: &str) -> Result<()> {
    if !url.starts_with(RELEASES_DOWNLOAD_PREFIX) {
        return Err(CoreError::Parse(
            "update asset URL is not a GitHub release download URL".into(),
        ));
    }
    if url.len() > 512 || !url.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(CoreError::Parse("update asset URL is invalid".into()));
    }
    let rest = &url[RELEASES_DOWNLOAD_PREFIX.len()..];
    let mut segments = rest.split('/');
    let tag = segments.next().unwrap_or_default();
    let asset = segments.next().unwrap_or_default();
    if tag.is_empty() || asset.is_empty() || segments.next().is_some() {
        return Err(CoreError::Parse("update asset URL is invalid".into()));
    }
    if tag == "." || tag == ".." || asset == "." || asset == ".." || asset.contains("..") {
        return Err(CoreError::Parse("update asset URL is invalid".into()));
    }
    if !url_segment_safe(tag) || !url_segment_safe(asset) {
        return Err(CoreError::Parse("update asset URL is invalid".into()));
    }
    Ok(())
}

fn sanitize_release_url(candidate: Option<&str>, tag: &str) -> String {
    let prefix = format!("https://github.com/{UPDATE_REPO}/releases/");
    if let Some(url) = candidate {
        let trimmed = url.trim();
        if trimmed.starts_with(&prefix)
            && trimmed.len() <= 512
            && !trimmed.contains("..")
            && trimmed
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'\\' | b'"' | b'<' | b'>'))
        {
            return trimmed.to_string();
        }
    }
    format!("https://github.com/{UPDATE_REPO}/releases/tag/{tag}")
}

/// Selects the best release asset for `platform` and `version`.
///
/// An asset whose name matches the exact version is preferred; otherwise a
/// platform-specific `Notes-…-x86_64.AppImage` or `Notes-Setup-….exe` name is
/// accepted.
pub fn select_asset<'a>(
    assets: &'a [UpdateAsset],
    version: &str,
    platform: UpdatePlatform,
) -> Option<&'a UpdateAsset> {
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let exact = match platform {
        UpdatePlatform::Linux => Some(format!("Notes-{version}-x86_64.AppImage")),
        UpdatePlatform::Windows => Some(format!("Notes-Setup-{version}.exe")),
        UpdatePlatform::Other => None,
    };
    if let Some(exact) = exact
        && let Some(asset) = assets
            .iter()
            .find(|asset| asset.name == exact && is_safe_asset_name(&asset.name))
    {
        return Some(asset);
    }
    assets.iter().find(|asset| {
        if !is_safe_asset_name(&asset.name) {
            return false;
        }
        match platform {
            UpdatePlatform::Linux => {
                asset.name.starts_with("Notes-")
                    && asset.name.ends_with("-x86_64.AppImage")
                    && asset.name.len() > "Notes--x86_64.AppImage".len()
            }
            UpdatePlatform::Windows => {
                asset.name.starts_with("Notes-Setup-")
                    && asset.name.ends_with(".exe")
                    && asset.name.len() > "Notes-Setup-.exe".len()
            }
            UpdatePlatform::Other => false,
        }
    })
}

/// Parses GitHub's latest-release JSON into an available update, if newer.
pub fn parse_latest_release(
    json: &str,
    current_version: &str,
    platform: UpdatePlatform,
) -> Result<Option<AvailableUpdate>> {
    let release: ReleaseResponse = serde_json::from_str(json).map_err(|err| {
        CoreError::Parse(bounded_text(
            &format!("could not parse update metadata: {err}"),
            MAX_ERROR_CHARS,
        ))
    })?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let tag = release.tag_name.trim();
    let version = normalize_version(tag)
        .ok_or_else(|| CoreError::Parse("update release tag is not a valid version".into()))?;
    let newer = is_newer_version(current_version, &version)
        .ok_or_else(|| CoreError::Parse("could not compare update versions".into()))?;
    if !newer {
        return Ok(None);
    }
    let assets: Vec<UpdateAsset> = release
        .assets
        .into_iter()
        .filter_map(|asset| {
            let name = asset.name?;
            let url = asset.browser_download_url?;
            if sanitize_asset_name(&name).is_none() || validate_asset_url(&url).is_err() {
                return None;
            }
            Some(UpdateAsset {
                name,
                url,
                size: asset.size.unwrap_or(0),
                sha256: asset.digest.as_deref().and_then(parse_sha256_digest),
            })
        })
        .collect();
    let selected = select_asset(&assets, &version, platform).cloned();
    let notes = release.body.and_then(|body| {
        let trimmed = body.trim();
        (!trimmed.is_empty()).then(|| bounded_text(trimmed, MAX_RELEASE_NOTES_CHARS))
    });
    let release_url = sanitize_release_url(release.html_url.as_deref(), tag);
    Ok(Some(AvailableUpdate {
        version,
        tag: tag.to_string(),
        release_url,
        asset: selected,
        notes,
    }))
}

/// Checks the public GitHub Releases API for a newer version.
///
/// Returns `Ok(None)` when the current version is up to date; errors are
/// bounded and contain no credentials.
pub fn check_for_update(current_version: &str) -> Result<Option<AvailableUpdate>> {
    if parse_version(current_version).is_none() {
        return Err(CoreError::Parse(
            "current application version is invalid".into(),
        ));
    }
    let agent = build_http_agent(
        &update_user_agent(current_version),
        CHECK_TIMEOUT,
        CHECK_TIMEOUT,
        CHECK_TIMEOUT,
    );
    let mut response = agent
        .get(LATEST_RELEASE_API_URL)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|err| CoreError::Parse(http_error_text("update check failed", err)))?;
    if !response.status().is_success() {
        return Err(CoreError::Parse(format!(
            "update check failed: HTTP {}",
            response.status().as_u16()
        )));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_API_RESPONSE_BYTES)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(|err| CoreError::Parse(http_error_text("could not read update metadata", err)))?;
    parse_latest_release(&body, current_version, current_platform())
}

/// Directory where downloaded update files are stored.
pub fn updates_directory() -> PathBuf {
    std::env::temp_dir().join("notes-updates")
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn create_unique_temp_file(directory: &Path, stem: &str) -> Result<(PathBuf, File)> {
    for _ in 0..8 {
        let counter = TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let path = directory.join(format!(".{stem}.part-{}-{counter}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(CoreError::Io(err)),
        }
    }
    Err(CoreError::Parse(
        "could not allocate a temporary update file".into(),
    ))
}

fn stream_to_file(reader: &mut impl Read, file: &mut File, max_bytes: u64) -> Result<()> {
    let mut buffer = [0u8; DOWNLOAD_BUFFER_BYTES];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .ok_or_else(|| CoreError::Parse("update download size overflow".into()))?;
        if total > max_bytes {
            return Err(CoreError::Parse(format!(
                "update download exceeds the allowed size of {max_bytes} bytes"
            )));
        }
        file.write_all(&buffer[..read])?;
    }
    file.flush()?;
    Ok(())
}

fn platform_magic(platform: UpdatePlatform) -> Option<&'static [u8]> {
    match platform {
        UpdatePlatform::Linux => Some(b"\x7fELF"),
        UpdatePlatform::Windows => Some(b"MZ"),
        UpdatePlatform::Other => None,
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; DOWNLOAD_BUFFER_BYTES];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn verify_downloaded_file(
    path: &Path,
    platform: UpdatePlatform,
    expected_size: u64,
    expected_sha256: Option<&str>,
) -> Result<()> {
    let actual_size = fs::metadata(path)?.len();
    if actual_size > MAX_UPDATE_BYTES {
        return Err(CoreError::Parse(format!(
            "downloaded update exceeds {MAX_UPDATE_BYTES} bytes"
        )));
    }
    if expected_size > 0 && actual_size != expected_size {
        return Err(CoreError::Parse(format!(
            "downloaded update size mismatch: expected {expected_size} bytes, got {actual_size}"
        )));
    }
    if let Some(magic) = platform_magic(platform) {
        let mut header = vec![0u8; magic.len()];
        let mut file = File::open(path)?;
        let mut read = 0usize;
        while read < header.len() {
            let count = file.read(&mut header[read..])?;
            if count == 0 {
                break;
            }
            read += count;
        }
        if read < magic.len() || header.as_slice() != magic {
            return Err(CoreError::Parse(
                "downloaded update is not a valid executable for this platform".into(),
            ));
        }
    }
    if let Some(expected) = expected_sha256 {
        let actual = sha256_file(path)?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(CoreError::Parse(
                "downloaded update failed SHA-256 verification".into(),
            ));
        }
    }
    Ok(())
}

fn copy_file_streaming(source: &Path, destination: &Path, mode: Option<u32>) -> Result<u64> {
    let mut source_file = File::open(source)?;
    let mut destination_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let mut buffer = [0u8; DOWNLOAD_BUFFER_BYTES];
    let mut total = 0u64;
    loop {
        let read = source_file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .ok_or_else(|| CoreError::Parse("update copy size overflow".into()))?;
        if total > MAX_UPDATE_BYTES {
            return Err(CoreError::Parse(format!(
                "update file exceeds {MAX_UPDATE_BYTES} bytes"
            )));
        }
        destination_file.write_all(&buffer[..read])?;
    }
    destination_file.flush()?;
    drop(destination_file);
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(destination, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    let source_len = fs::metadata(source)?.len();
    let destination_len = fs::metadata(destination)?.len();
    if destination_len != source_len || destination_len != total {
        return Err(CoreError::Parse("copied update size mismatch".into()));
    }
    Ok(total)
}

fn replace_appimage(downloaded: &Path, target: &Path) -> Result<()> {
    let Some(file_name) = target.file_name() else {
        return Err(CoreError::Parse(
            "running AppImage path has no file name".into(),
        ));
    };
    let Some(parent) = target.parent() else {
        return Err(CoreError::Parse(
            "running AppImage path has no parent directory".into(),
        ));
    };
    let mut temp_name = OsString::from(".");
    temp_name.push(file_name);
    temp_name.push(format!(".update-{}.tmp", std::process::id()));
    let temp_path = parent.join(temp_name);
    let _ = fs::remove_file(&temp_path);
    let mut guard = TempFileGuard::new(temp_path.clone());
    copy_file_streaming(downloaded, &temp_path, Some(0o755))?;
    fs::rename(&temp_path, target)?;
    guard.disarm();
    Ok(())
}

/// Downloads a verified update asset into the updates directory.
///
/// The file is streamed to a unique temporary file, checked for maximum size,
/// expected byte length, SHA-256 digest (when provided), and executable magic
/// for the current platform, marked executable on Unix, and atomically renamed
/// to its sanitized asset name.
pub fn download_update(asset: &UpdateAsset, version: &str) -> Result<PathBuf> {
    validate_asset_url(&asset.url)?;
    let name = sanitize_asset_name(&asset.name)
        .ok_or_else(|| CoreError::Parse("update asset name is invalid".into()))?;
    let version = version.trim();
    if version.is_empty()
        || version.len() > 64
        || version
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(CoreError::Parse("update version is invalid".into()));
    }
    if asset.size > MAX_UPDATE_BYTES {
        return Err(CoreError::Parse(format!(
            "update asset is too large ({} bytes; maximum is {MAX_UPDATE_BYTES})",
            asset.size
        )));
    }
    let updates_dir = updates_directory();
    fs::create_dir_all(&updates_dir)?;
    let agent = build_http_agent(
        &update_user_agent(version),
        DOWNLOAD_CONNECT_TIMEOUT,
        DOWNLOAD_READ_TIMEOUT,
        DOWNLOAD_TIMEOUT,
    );
    let mut response = agent
        .get(&asset.url)
        .header("Accept", "application/octet-stream")
        .call()
        .map_err(|err| CoreError::Parse(http_error_text("update download failed", err)))?;
    if !response.status().is_success() {
        return Err(CoreError::Parse(format!(
            "update download failed: HTTP {}",
            response.status().as_u16()
        )));
    }
    let max_bytes = if asset.size > 0 {
        asset.size.min(MAX_UPDATE_BYTES)
    } else {
        MAX_UPDATE_BYTES
    };
    let (temp_path, mut temp_file) = create_unique_temp_file(&updates_dir, &name)?;
    let mut guard = TempFileGuard::new(temp_path.clone());
    let write_result = {
        let mut reader = response.body_mut().as_reader();
        stream_to_file(&mut reader, &mut temp_file, max_bytes)
    };
    drop(temp_file);
    write_result?;
    verify_downloaded_file(
        &temp_path,
        current_platform(),
        asset.size,
        asset.sha256.as_deref(),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o755))?;
    }
    let final_path = updates_dir.join(&name);
    fs::rename(&temp_path, &final_path)?;
    guard.disarm();
    Ok(final_path)
}

/// Downloads and installs an available update according to platform rules.
///
/// * Linux: replaces the running AppImage atomically when `APPIMAGE` points to
///   an existing file (returns [`InstallOutcome::RestartRequired`]); otherwise
///   downloads it for manual use ([`InstallOutcome::Downloaded`]).
/// * Windows: downloads and starts the Inno Setup installer silently, returning
///   [`InstallOutcome::InstallerStarted`]; the caller should quit the app.
/// * Other platforms: downloads the file for manual installation.
pub fn install_update(update: &AvailableUpdate) -> Result<InstallOutcome> {
    let asset = update.asset.as_ref().ok_or_else(|| {
        CoreError::Parse("no matching update asset is available for this platform".into())
    })?;
    let downloaded = download_update(asset, &update.version)?;
    match current_platform() {
        UpdatePlatform::Linux => {
            if let Some(appimage) = std::env::var_os("APPIMAGE") {
                let target = PathBuf::from(appimage);
                if target.is_file() {
                    replace_appimage(&downloaded, &target)?;
                    return Ok(InstallOutcome::RestartRequired {
                        version: update.version.clone(),
                    });
                }
            }
            Ok(InstallOutcome::Downloaded {
                path: downloaded,
                version: update.version.clone(),
            })
        }
        UpdatePlatform::Windows => {
            Command::new(&downloaded)
                .args([
                    "/SILENT",
                    "/SUPPRESSMSGBOXES",
                    "/NORESTART",
                    "/CLOSEAPPLICATIONS",
                ])
                .spawn()
                .map_err(|err| {
                    CoreError::Parse(bounded_text(
                        &format!("could not start update installer: {err}"),
                        MAX_ERROR_CHARS,
                    ))
                })?;
            Ok(InstallOutcome::InstallerStarted {
                version: update.version.clone(),
            })
        }
        UpdatePlatform::Other => Ok(InstallOutcome::Downloaded {
            path: downloaded,
            version: update.version.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_dir(label: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "notes-update-test-{}-{label}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_asset(name: &str, url: &str) -> UpdateAsset {
        UpdateAsset {
            name: name.to_string(),
            url: url.to_string(),
            size: 100,
            sha256: None,
        }
    }

    fn download_url(version: &str, name: &str) -> String {
        format!("{RELEASES_DOWNLOAD_PREFIX}v{version}/{name}")
    }

    #[test]
    fn version_comparison_matrix() {
        assert_eq!(is_newer_version("0.2.0", "0.2.0"), Some(false));
        assert_eq!(is_newer_version("0.2.0", "v0.2.0"), Some(false));
        assert_eq!(is_newer_version("0.2.0", "0.2.1"), Some(true));
        assert_eq!(is_newer_version("0.2.0", "v0.2.1"), Some(true));
        assert_eq!(is_newer_version("0.2.0", "0.3.0"), Some(true));
        assert_eq!(is_newer_version("0.2.0", "1.0.0"), Some(true));
        assert_eq!(is_newer_version("0.2.0", "0.2.0-rc.1"), Some(false));
        assert_eq!(is_newer_version("0.2.0-rc.1", "0.2.0"), Some(true));
        assert_eq!(is_newer_version("0.2.0-rc.1", "0.2.0-rc.2"), Some(true));
        assert_eq!(is_newer_version("1.0.0-alpha", "1.0.0-alpha.1"), Some(true));
        assert_eq!(
            is_newer_version("1.0.0-alpha.1", "1.0.0-alpha.beta"),
            Some(true)
        );
        assert_eq!(
            is_newer_version("1.0.0-beta.2", "1.0.0-beta.11"),
            Some(true)
        );
        assert_eq!(is_newer_version("0.2.0", "1.0.0+build.5"), Some(true));
        assert_eq!(
            is_newer_version("1.0.0+build.5", "1.0.0+build.6"),
            Some(false)
        );
        assert_eq!(is_newer_version("0.2.0", "not-a-version"), None);
        assert_eq!(is_newer_version("not-a-version", "0.2.0"), None);
        assert_eq!(is_newer_version("0.2", "0.2.1"), None);
        assert_eq!(is_newer_version("0.2.0", "0.2.0.1"), None);
        assert_eq!(is_newer_version("0.2.0", "0.2.1-"), None);
        assert_eq!(is_newer_version("0.2.0", ""), None);
        assert_eq!(normalize_version("v0.3.0"), Some("0.3.0".to_string()));
        assert_eq!(
            normalize_version("v0.3.0-rc.1"),
            Some("0.3.0-rc.1".to_string())
        );
        assert_eq!(normalize_version("0.3.0"), None);
        assert_eq!(normalize_version("v0.3"), None);
        assert_eq!(normalize_version("v0.3.0/../../x"), None);
        assert_eq!(normalize_version("v"), None);
    }

    #[test]
    fn digest_parsing_accepts_sha256_prefix_only() {
        assert_eq!(parse_sha256_digest("sha256:abc"), Some("abc".to_string()));
        assert_eq!(
            parse_sha256_digest("  sha256:ABCDEF0123  "),
            Some("abcdef0123".to_string())
        );
        assert_eq!(parse_sha256_digest("md5:abc"), None);
        assert_eq!(parse_sha256_digest("sha256:"), None);
        assert_eq!(parse_sha256_digest("sha256:xyz"), None);
        assert_eq!(parse_sha256_digest(""), None);
    }

    #[test]
    fn asset_selection_prefers_exact_version_then_suffix() {
        let assets = vec![
            sample_asset(
                "Notes-0.2.9-x86_64.AppImage",
                &download_url("0.2.9", "Notes-0.2.9-x86_64.AppImage"),
            ),
            sample_asset(
                "Notes-0.3.0-x86_64.AppImage",
                &download_url("0.3.0", "Notes-0.3.0-x86_64.AppImage"),
            ),
            sample_asset(
                "Notes-Setup-0.2.9.exe",
                &download_url("0.2.9", "Notes-Setup-0.2.9.exe"),
            ),
            sample_asset(
                "Notes-Setup-0.3.0.exe",
                &download_url("0.3.0", "Notes-Setup-0.3.0.exe"),
            ),
            sample_asset(
                "Other-0.3.0-x86_64.AppImage",
                &download_url("0.3.0", "Other-0.3.0-x86_64.AppImage"),
            ),
        ];
        assert_eq!(
            select_asset(&assets, "0.3.0", UpdatePlatform::Linux).map(|asset| asset.name.as_str()),
            Some("Notes-0.3.0-x86_64.AppImage")
        );
        assert_eq!(
            select_asset(&assets, "0.3.0", UpdatePlatform::Windows)
                .map(|asset| asset.name.as_str()),
            Some("Notes-Setup-0.3.0.exe")
        );
        assert_eq!(select_asset(&assets, "0.3.0", UpdatePlatform::Other), None);

        let linux_fallback = vec![sample_asset(
            "Notes-0.1.0-x86_64.AppImage",
            &download_url("0.1.0", "Notes-0.1.0-x86_64.AppImage"),
        )];
        assert_eq!(
            select_asset(&linux_fallback, "0.3.0", UpdatePlatform::Linux)
                .map(|asset| asset.name.as_str()),
            Some("Notes-0.1.0-x86_64.AppImage")
        );
        let windows_fallback = vec![sample_asset(
            "Notes-Setup-0.1.0.exe",
            &download_url("0.1.0", "Notes-Setup-0.1.0.exe"),
        )];
        assert_eq!(
            select_asset(&windows_fallback, "0.3.0", UpdatePlatform::Windows)
                .map(|asset| asset.name.as_str()),
            Some("Notes-Setup-0.1.0.exe")
        );
        let misses = vec![
            sample_asset(
                "Notes-x86_64.AppImage",
                &download_url("0.3.0", "Notes-x86_64.AppImage"),
            ),
            sample_asset(
                "Notes-Setup-.exe",
                &download_url("0.3.0", "Notes-Setup-.exe"),
            ),
        ];
        assert_eq!(select_asset(&misses, "0.3.0", UpdatePlatform::Linux), None);
        assert_eq!(
            select_asset(&misses, "0.3.0", UpdatePlatform::Windows),
            None
        );
    }

    #[test]
    fn asset_url_validation_rejects_non_release_urls() {
        let good =
            "https://github.com/beyhano/notes/releases/download/v0.3.0/Notes-0.3.0-x86_64.AppImage";
        assert!(validate_asset_url(good).is_ok());
        assert!(
            validate_asset_url(
                "https://github.com/beyhano/notes/releases/download/v0.3.0/Notes-Setup-0.3.0.exe"
            )
            .is_ok()
        );
        for bad in [
            "http://github.com/beyhano/notes/releases/download/v0.3.0/a.AppImage",
            "https://evil.example/beyhano/notes/releases/download/v0.3.0/a.AppImage",
            "https://github.com/other/notes/releases/download/v0.3.0/a.AppImage",
            "https://github.com/beyhano/notes/releases/tag/v0.3.0",
            "https://github.com/beyhano/notes/releases/download/v0.3.0/../a",
            "https://github.com/beyhano/notes/releases/download/v0.3.0/a/extra",
            "https://github.com/beyhano/notes/releases/download/v0.3.0/",
            "https://github.com/beyhano/notes/releases/download//a",
            "ftp://github.com/beyhano/notes/releases/download/v0.3.0/a",
            "https://github.com/beyhano/notes/releases/download/v0.3.0/a?x=1",
            "https://github.com/beyhano/notes/releases/download/v0.3.0/a b",
        ] {
            assert!(validate_asset_url(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn asset_names_are_sanitized_to_one_safe_component() {
        assert_eq!(
            sanitize_asset_name("Notes-Setup-0.3.0.exe"),
            Some("Notes-Setup-0.3.0.exe".to_string())
        );
        assert_eq!(
            sanitize_asset_name("  Notes-0.3.0-x86_64.AppImage  "),
            Some("Notes-0.3.0-x86_64.AppImage".to_string())
        );
        for bad in [
            "",
            "   ",
            ".",
            "..",
            "a/b",
            "a\\b",
            "../Notes.exe",
            "Notes..exe",
            "Notes Setup.exe",
            "Notes:Setup.exe",
        ] {
            assert_eq!(sanitize_asset_name(bad), None, "should reject {bad:?}");
        }
    }

    #[test]
    fn release_json_with_draft_or_prerelease_is_not_an_update() {
        let base = r#"{
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/beyhano/notes/releases/tag/v0.3.0",
            "body": "Notes",
            "draft": DRAFT,
            "prerelease": PRE,
            "assets": [
                {"name":"Notes-0.3.0-x86_64.AppImage","browser_download_url":"https://github.com/beyhano/notes/releases/download/v0.3.0/Notes-0.3.0-x86_64.AppImage","size":10,"digest":"sha256:abcd"}
            ]
        }"#;
        let draft = base.replace("DRAFT", "true").replace("PRE", "false");
        assert_eq!(
            parse_latest_release(&draft, "0.2.0", UpdatePlatform::Linux).unwrap(),
            None
        );
        let prerelease = base.replace("DRAFT", "false").replace("PRE", "true");
        assert_eq!(
            parse_latest_release(&prerelease, "0.2.0", UpdatePlatform::Linux).unwrap(),
            None
        );
        let normal = base.replace("DRAFT", "false").replace("PRE", "false");
        assert!(
            parse_latest_release(&normal, "0.2.0", UpdatePlatform::Linux)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn release_json_parses_version_assets_digest_notes_and_platforms() {
        let json = r#"{
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/beyhano/notes/releases/tag/v0.3.0",
            "body": "  Release notes here  ",
            "draft": false,
            "prerelease": false,
            "ignored_field": {"nested": [1, 2, 3]},
            "assets": [
                {"name":"Notes-0.3.0-x86_64.AppImage","browser_download_url":"https://github.com/beyhano/notes/releases/download/v0.3.0/Notes-0.3.0-x86_64.AppImage","size":123,"digest":"sha256:ABCDEF0123"},
                {"name":"Notes-Setup-0.3.0.exe","browser_download_url":"https://github.com/beyhano/notes/releases/download/v0.3.0/Notes-Setup-0.3.0.exe","size":456,"digest":"sha256:deadbeef"},
                {"name":"unrelated.zip","browser_download_url":"https://github.com/beyhano/notes/releases/download/v0.3.0/unrelated.zip","size":1}
            ]
        }"#;
        let update = parse_latest_release(json, "0.2.0", UpdatePlatform::Linux)
            .unwrap()
            .unwrap();
        assert_eq!(update.version, "0.3.0");
        assert_eq!(update.tag, "v0.3.0");
        assert_eq!(
            update.release_url,
            "https://github.com/beyhano/notes/releases/tag/v0.3.0"
        );
        assert_eq!(update.notes.as_deref(), Some("Release notes here"));
        let asset = update.asset.unwrap();
        assert_eq!(asset.name, "Notes-0.3.0-x86_64.AppImage");
        assert_eq!(asset.size, 123);
        assert_eq!(asset.sha256.as_deref(), Some("abcdef0123"));

        let windows = parse_latest_release(json, "0.2.0", UpdatePlatform::Windows)
            .unwrap()
            .unwrap()
            .asset
            .unwrap();
        assert_eq!(windows.name, "Notes-Setup-0.3.0.exe");
        assert_eq!(windows.size, 456);
        assert_eq!(windows.sha256.as_deref(), Some("deadbeef"));

        assert_eq!(
            parse_latest_release(json, "0.3.0", UpdatePlatform::Linux).unwrap(),
            None
        );
        assert_eq!(
            parse_latest_release(json, "0.4.0", UpdatePlatform::Linux).unwrap(),
            None
        );
        let other = parse_latest_release(json, "0.2.0", UpdatePlatform::Other)
            .unwrap()
            .unwrap();
        assert_eq!(other.asset, None);
    }

    #[test]
    fn release_json_handles_missing_assets_invalid_tags_and_bad_urls() {
        let no_assets = r#"{"tag_name":"v0.3.0","assets":[]}"#;
        let update = parse_latest_release(no_assets, "0.2.0", UpdatePlatform::Linux)
            .unwrap()
            .unwrap();
        assert_eq!(update.asset, None);
        assert_eq!(
            update.release_url,
            "https://github.com/beyhano/notes/releases/tag/v0.3.0"
        );

        for bad in [
            r#"{"tag_name":"0.3.0","assets":[]}"#,
            r#"{"tag_name":"vnot-version","assets":[]}"#,
            r#"{"tag_name":"v0.3.0/evil","assets":[]}"#,
            r#"{"assets":[]}"#,
            r#"not json"#,
            r#"{"tag_name":42,"assets":[]}"#,
        ] {
            let err = parse_latest_release(bad, "0.2.0", UpdatePlatform::Linux).unwrap_err();
            assert!(err.to_string().len() <= MAX_ERROR_CHARS + 64, "{err}");
        }

        let bad_url = r#"{
            "tag_name": "v0.3.0",
            "html_url": "javascript:alert(1)",
            "body": "",
            "assets": [
                {"name":"Notes-0.3.0-x86_64.AppImage","browser_download_url":"https://evil.example/Notes-0.3.0-x86_64.AppImage","size":5}
            ]
        }"#;
        let update = parse_latest_release(bad_url, "0.2.0", UpdatePlatform::Linux)
            .unwrap()
            .unwrap();
        assert_eq!(update.asset, None);
        assert_eq!(update.notes, None);
        assert_eq!(
            update.release_url,
            "https://github.com/beyhano/notes/releases/tag/v0.3.0"
        );
    }

    #[test]
    fn verification_helpers_check_magic_size_digest_and_mode() {
        let dir = test_dir("verify");
        let elf_path = dir.join("good.AppImage");
        let elf_bytes = b"\x7fELF\x02\x01\x01\x00test-payload";
        fs::write(&elf_path, elf_bytes).unwrap();
        let digest = sha256_file(&elf_path).unwrap();
        assert_eq!(digest.len(), 64);
        assert!(
            verify_downloaded_file(
                &elf_path,
                UpdatePlatform::Linux,
                elf_bytes.len() as u64,
                Some(&digest)
            )
            .is_ok()
        );
        assert!(verify_downloaded_file(&elf_path, UpdatePlatform::Linux, 0, Some(&digest)).is_ok());
        assert!(verify_downloaded_file(&elf_path, UpdatePlatform::Linux, 999, None).is_err());
        assert!(
            verify_downloaded_file(&elf_path, UpdatePlatform::Linux, 0, Some("deadbeef")).is_err()
        );
        assert!(verify_downloaded_file(&elf_path, UpdatePlatform::Windows, 0, None).is_err());
        assert!(verify_downloaded_file(&elf_path, UpdatePlatform::Other, 0, None).is_ok());

        let exe_path = dir.join("setup.exe");
        fs::write(&exe_path, b"MZ\x90\x00payload").unwrap();
        assert!(verify_downloaded_file(&exe_path, UpdatePlatform::Windows, 0, None).is_ok());
        assert!(verify_downloaded_file(&exe_path, UpdatePlatform::Linux, 0, None).is_err());

        let short_path = dir.join("short.bin");
        fs::write(&short_path, b"MZ").unwrap();
        assert!(verify_downloaded_file(&short_path, UpdatePlatform::Linux, 0, None).is_err());

        let copied = dir.join("copied.bin");
        copy_file_streaming(&elf_path, &copied, Some(0o755)).unwrap();
        assert_eq!(fs::read(&copied).unwrap(), elf_bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&copied).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }
        assert!(copy_file_streaming(&elf_path, &copied, Some(0o755)).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_appimage_atomically_swaps_target_with_executable_copy() {
        let dir = test_dir("replace");
        let target = dir.join("App.AppImage");
        fs::write(&target, b"old-appimage-bytes").unwrap();
        let downloaded = dir.join("downloaded.AppImage");
        let new_bytes = b"\x7fELFnew-appimage-bytes";
        fs::write(&downloaded, new_bytes).unwrap();
        replace_appimage(&downloaded, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), new_bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".update-") && name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_and_install_reject_invalid_inputs_without_network() {
        let valid_url = download_url("0.3.0", "Notes-0.3.0-x86_64.AppImage");
        let bad_url = UpdateAsset {
            name: "Notes-0.3.0-x86_64.AppImage".to_string(),
            url: "https://evil.example/Notes.AppImage".to_string(),
            size: 1,
            sha256: None,
        };
        assert!(download_update(&bad_url, "0.3.0").is_err());

        let bad_name = UpdateAsset {
            name: "../evil".to_string(),
            url: valid_url.clone(),
            size: 1,
            sha256: None,
        };
        assert!(download_update(&bad_name, "0.3.0").is_err());

        let too_large = UpdateAsset {
            name: "Notes-0.3.0-x86_64.AppImage".to_string(),
            url: valid_url,
            size: MAX_UPDATE_BYTES + 1,
            sha256: None,
        };
        assert!(download_update(&too_large, "0.3.0").is_err());

        let mut update = AvailableUpdate {
            version: "0.3.0".to_string(),
            tag: "v0.3.0".to_string(),
            release_url: "https://github.com/beyhano/notes/releases/tag/v0.3.0".to_string(),
            asset: None,
            notes: None,
        };
        let err = install_update(&update).unwrap_err().to_string();
        assert!(err.contains("no matching update asset"), "{err}");
        update.asset = Some(bad_url);
        assert!(install_update(&update).is_err());
    }
}
