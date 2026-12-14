//! Locating, downloading and installing the official Aether binary.
//!
//! The GUI never builds Aether itself. It fetches the release published by
//! `CluvexStudio/Aether`, verifies the SHA-256 GitHub records for the asset, extracts it
//! into the app's data directory, and runs that copy.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncWriteExt;

use crate::fields::expand_tilde;

const API_LATEST: &str = "https://api.github.com/repos/CluvexStudio/Aether/releases/latest";
const PROJECT_URL: &str = "https://github.com/CluvexStudio/Aether";

static DOWNLOADING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryInfo {
    pub found: bool,
    pub path: String,
    pub version: Option<String>,
    pub source: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub tag: String,
    pub name: String,
    pub published_at: String,
    pub notes: String,
    pub url: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct DownloadProgress {
    phase: &'static str,
    downloaded: u64,
    total: u64,
}

pub struct Resolved {
    pub path: PathBuf,
    pub source: String,
}

pub fn bin_name() -> &'static str {
    if cfg!(windows) {
        "aether.exe"
    } else {
        "aether"
    }
}

pub fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not find the app data folder: {error}"))?
        .join("data");
    fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;
    Ok(dir)
}

pub fn bin_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not find the app data folder: {error}"))?
        .join("bin");
    fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;
    Ok(dir)
}

fn download_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not find the app data folder: {error}"))?
        .join("downloads");
    fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;
    Ok(dir)
}

pub fn managed_binary(app: &AppHandle) -> Option<PathBuf> {
    bin_dir(app).ok().map(|dir| dir.join(bin_name()))
}

/// First usable binary wins. A custom path is explicit, so it is checked first.
pub fn resolve(app: &AppHandle, custom: Option<&str>) -> Option<Resolved> {
    if let Some(raw) = custom.map(str::trim).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(expand_tilde(raw));
        if usable(&path) {
            return Some(Resolved {
                path,
                source: "custom".into(),
            });
        }
    }

    if let Some(raw) = std::env::var_os("AETHER_BIN") {
        let path = PathBuf::from(raw);
        if usable(&path) {
            return Some(Resolved {
                path,
                source: "environment".into(),
            });
        }
    }

    if let Some(path) = managed_binary(app) {
        if usable(&path) {
            return Some(Resolved {
                path,
                source: "downloaded".into(),
            });
        }
    }

    if let Ok(resource) = app.path().resource_dir() {
        for candidate in [
            resource.join(bin_name()),
            resource.join("bin").join(bin_name()),
        ] {
            if usable(&candidate) {
                return Some(Resolved {
                    path: candidate,
                    source: "bundled".into(),
                });
            }
        }
    }

    if let Some(path) = which(bin_name()) {
        return Some(Resolved {
            path,
            source: "system".into(),
        });
    }

    #[cfg(debug_assertions)]
    for candidate in dev_candidates() {
        if usable(&candidate) {
            return Some(Resolved {
                path: candidate,
                source: "development build".into(),
            });
        }
    }

    None
}

pub fn info(app: &AppHandle, custom: Option<&str>) -> BinaryInfo {
    match resolve(app, custom) {
        Some(resolved) => {
            let version = version_of(&resolved.path);
            // An install made before the whole release folder was kept has the engine but not
            // the transports beside it, so region handshakes fail inside the engine.
            let stale = version.is_some()
                && resolved.source == "downloaded"
                && !has_transports(&resolved.path);
            let note = if stale {
                Some(
                    "This engine was installed without its pt/ transports, so region handshakes \
                     will fail. Press Download latest to replace it."
                        .to_string(),
                )
            } else if version.is_none() {
                Some(if cfg!(target_os = "macos") {
                    format!(
                        "The file exists but did not answer --version. If macOS blocked it, run: \
                         xattr -d com.apple.quarantine \"{}\"",
                        resolved.path.display()
                    )
                } else {
                    "The file exists but did not answer --version. It may be for another platform."
                        .to_string()
                })
            } else {
                None
            };
            BinaryInfo {
                found: true,
                path: resolved.path.display().to_string(),
                version,
                source: resolved.source,
                note,
            }
        }
        None => BinaryInfo {
            found: false,
            path: String::new(),
            version: None,
            source: "missing".into(),
            note: None,
        },
    }
}

/// The psiphon transport is shipped in the release folder, under pt/.
fn has_transports(engine: &Path) -> bool {
    let Some(dir) = engine.parent() else {
        return false;
    };
    let transport = if cfg!(windows) {
        "psiphon-tunnel-core.exe"
    } else {
        "psiphon-tunnel-core"
    };
    dir.join("pt").join(transport).is_file() || dir.join(transport).is_file()
}

fn version_of(path: &Path) -> Option<String> {
    let output = Command::new(path).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let mut text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    }
    text.split_whitespace()
        .last()
        .map(|value| value.to_string())
}

fn usable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        return fs::metadata(path)
            .map(|meta| meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false);
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn which(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| usable(candidate))
}

#[cfg(debug_assertions)]
fn dev_candidates() -> Vec<PathBuf> {
    // GUI/src-tauri -> GUI -> repository root that also holds Aether/
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let gui = manifest.parent().unwrap_or(&manifest);
    let root = gui.parent().unwrap_or(gui);
    vec![
        root.join("Aether/aether/target/release").join(bin_name()),
        root.join("Aether/aether/target/debug").join(bin_name()),
        gui.join("../Aether/aether/target/release").join(bin_name()),
        gui.join("../Aether/aether/target/debug").join(bin_name()),
    ]
}

pub async fn release_value() -> Result<serde_json::Value, String> {
    let client = api_client()?;
    let response = client
        .get(API_LATEST)
        .send()
        .await
        .map_err(|error| format!("Could not reach GitHub: {error}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "GitHub answered {status} while looking for the latest Aether release.{}",
            rate_limit_hint(status, &body)
        ));
    }
    serde_json::from_str(&body).map_err(|error| format!("GitHub sent an unreadable reply: {error}"))
}

pub async fn release_info() -> Result<ReleaseInfo, String> {
    let release = release_value().await?;
    Ok(ReleaseInfo {
        tag: release["tag_name"]
            .as_str()
            .unwrap_or("unknown")
            .to_string(),
        name: release["name"].as_str().unwrap_or("").to_string(),
        published_at: release["published_at"].as_str().unwrap_or("").to_string(),
        notes: release["body"].as_str().unwrap_or("").to_string(),
        url: release["html_url"]
            .as_str()
            .unwrap_or(PROJECT_URL)
            .to_string(),
    })
}

fn rate_limit_hint(status: reqwest::StatusCode, body: &str) -> String {
    if status.as_u16() == 403 && body.contains("rate limit") {
        " GitHub limits anonymous requests; try again in a few minutes.".to_string()
    } else {
        String::new()
    }
}

pub(crate) fn api_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!(
            "Aether - Client/{} (+{PROJECT_URL})",
            env!("CARGO_PKG_VERSION")
        ))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(900))
        .build()
        .map_err(|error| format!("Could not build the HTTP client: {error}"))
}

/// One click: resolve the latest official release, check its checksum, install it.
pub async fn download(app: &AppHandle) -> Result<BinaryInfo, String> {
    let _guard = DownloadGuard::acquire()?;

    if crate::tunnel::is_running(app) {
        return Err("Stop the tunnel before replacing the engine.".into());
    }

    emit_progress(app, "resolving", 0, 0);
    let release = release_value().await?;
    let tag = release["tag_name"].as_str().unwrap_or("latest");
    let assets = release["assets"]
        .as_array()
        .ok_or("The release has no assets.")?;

    let wanted = asset_name()?;
    let asset = assets
        .iter()
        .find(|asset| asset["name"].as_str() == Some(wanted))
        .ok_or_else(|| {
            format!(
                "Release {tag} does not contain {wanted}. This platform has no official build yet; \
                 build Aether from source and point Aether - Client at the binary in Setup."
            )
        })?;

    let url = asset["browser_download_url"]
        .as_str()
        .ok_or("The release asset has no download URL.")?;
    let total = asset["size"].as_u64().unwrap_or(0);
    let expected = expected_sha(asset, url).await?;

    let downloads = download_dir(app)?;
    let archive = downloads.join(wanted);
    let _ = fs::remove_file(&archive);

    emit_progress(app, "downloading", 0, total);

    let client = api_client()?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("The download failed: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("GitHub answered {status} for the download."));
    }

    let mut file = tokio::fs::File::create(&archive)
        .await
        .map_err(|error| format!("Could not create {}: {error}", archive.display()))?;
    let mut stream = response.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| format!("The download stopped: {error}"))?;
        file.write_all(&chunk)
            .await
            .map_err(|error| format!("Could not write the download: {error}"))?;
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(150) {
            emit_progress(app, "downloading", downloaded, total);
            last_emit = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|error| format!("Could not finish the download: {error}"))?;
    drop(file);
    emit_progress(app, "downloading", downloaded, total);

    emit_progress(app, "verifying", downloaded, total);
    let to_hash = archive.clone();
    let actual = tauri::async_runtime::spawn_blocking(move || sha256_file(&to_hash))
        .await
        .map_err(|error| format!("The checksum task failed: {error}"))??;
    if !actual.eq_ignore_ascii_case(&expected) {
        let _ = fs::remove_file(&archive);
        return Err(format!(
            "Checksum mismatch. Expected {expected}, got {actual}. The download was discarded."
        ));
    }

    emit_progress(app, "extracting", downloaded, total);
    let extract_root = downloads.join("extract");
    let extract_for_task = extract_root.clone();
    let archive_for_task = archive.clone();
    let target_dir = bin_dir(app)?;
    let installed = tauri::async_runtime::spawn_blocking(move || {
        install_from_archive(&archive_for_task, &extract_for_task, &target_dir)
    })
    .await
    .map_err(|error| format!("The install task failed: {error}"))??;

    let _ = fs::remove_file(&archive);
    let _ = fs::remove_dir_all(&extract_root);

    emit_progress(app, "done", downloaded, total);
    let _ = installed;
    Ok(info(app, None))
}

fn install_from_archive(
    archive: &Path,
    extract_root: &Path,
    target_dir: &Path,
) -> Result<PathBuf, String> {
    if extract_root.exists() {
        let _ = fs::remove_dir_all(extract_root);
    }
    fs::create_dir_all(extract_root)
        .map_err(|error| format!("Could not create {}: {error}", extract_root.display()))?;

    let name = archive
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let flag = if name.ends_with(".zip") {
        "-xf"
    } else {
        "-xzf"
    };
    let output = Command::new("tar")
        .arg(flag)
        .arg(archive)
        .arg("-C")
        .arg(extract_root)
        .output()
        .map_err(|error| {
            format!(
                "Could not run tar to unpack the release ({error}). Windows 10+, macOS and Linux \
                 include it; on an older system, extract the archive yourself and use a custom \
                 binary path in Setup."
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "Could not unpack the release: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    install_payload(extract_root, target_dir)
}

/// Copy the release payload, not just the engine.
///
/// Aether starts `psiphon-tunnel-core` from the folder beside its own executable and from
/// `pt/` under it (`aether/src/psiphon.rs`), and it does the same for `lyrebird`. Installing
/// only `aether` left those behind and made `--handshake-via` fail with "psiphon needs the
/// psiphon-tunnel-core console client". So the directory that holds the engine is installed
/// whole: the engine, `pt/`, and the licences that travel with them.
fn install_payload(extract_root: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    let found = find_named(extract_root, bin_name()).ok_or_else(|| {
        format!(
            "The archive did not contain {}. Nothing was installed.",
            bin_name()
        )
    })?;
    let payload = found
        .parent()
        .ok_or_else(|| "The unpacked archive has no usable folder.".to_string())?
        .to_path_buf();

    clear_dir(target_dir)?;
    copy_tree(&payload, target_dir)?;

    let target = target_dir.join(bin_name());
    if !target.is_file() {
        return Err(format!(
            "The archive held {} but it was not installed. Nothing is usable.",
            bin_name()
        ));
    }

    mark_executable(&target)?;
    for transport in ["psiphon-tunnel-core", "psiphon", "lyrebird"] {
        let candidate = target_dir
            .join("pt")
            .join(format!("{transport}{}", exe_suffix()));
        if candidate.is_file() {
            mark_executable(&candidate)?;
        }
    }

    #[cfg(target_os = "macos")]
    {
        // A downloaded archive is quarantined. The checksum already proved where it came
        // from; clear the flag so Gatekeeper does not refuse the child process.
        let _ = Command::new("xattr")
            .args(["-dr", "com.apple.quarantine"])
            .arg(target_dir)
            .status();
    }

    Ok(target)
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

/// Empty the managed `bin` folder before a reinstall so a transport from an older release
/// cannot linger next to a newer engine.
fn clear_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir)
        .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;
    let entries =
        fs::read_dir(dir).map_err(|error| format!("Could not read {}: {error}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let removed = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        removed.map_err(|error| {
            format!(
                "Could not replace {}: {error}. Stop any running Aether process and try again.",
                path.display()
            )
        })?;
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to)
        .map_err(|error| format!("Could not create {}: {error}", to.display()))?;
    let entries = fs::read_dir(from)
        .map_err(|error| format!("Could not read {}: {error}", from.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let destination = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &destination)?;
        } else {
            fs::copy(&path, &destination).map_err(|error| {
                format!(
                    "Could not install {} to {}: {error}",
                    path.display(),
                    destination.display()
                )
            })?;
        }
    }
    Ok(())
}

fn mark_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .map_err(|error| format!("Could not mark {} executable: {error}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn find_named(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|value| value.to_str()) == Some(name) {
                return Some(path);
            }
        }
    }
    None
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file =
        fs::File::open(path).map_err(|error| format!("Could not open the download: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("Could not read the download: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub(crate) async fn expected_sha(asset: &serde_json::Value, url: &str) -> Result<String, String> {
    if let Some(digest) = asset["digest"].as_str() {
        if let Some(hash) = digest.strip_prefix("sha256:") {
            if is_sha256(hash) {
                return Ok(hash.to_ascii_lowercase());
            }
        }
    }

    let client = api_client()?;
    let sha_url = format!("{url}.sha256");
    let response = client
        .get(&sha_url)
        .send()
        .await
        .map_err(|error| format!("Could not fetch the checksum: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "The release has no usable checksum (GitHub answered {} for {sha_url}).",
            response.status()
        ));
    }
    let text = response
        .text()
        .await
        .map_err(|error| format!("Could not read the checksum: {error}"))?;
    let hash = text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !is_sha256(&hash) {
        return Err("The published checksum is not a SHA-256 value.".into());
    }
    Ok(hash)
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn asset_name() -> Result<&'static str, String> {
    if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            return Ok("aether-macos-arm64.tar.gz");
        }
        if cfg!(target_arch = "x86_64") {
            return Ok("aether-macos-x86_64.tar.gz");
        }
    }
    if cfg!(target_os = "windows") && cfg!(target_arch = "x86_64") {
        return Ok("aether-windows-x86_64.zip");
    }
    if cfg!(target_os = "linux") {
        if cfg!(target_arch = "x86_64") {
            return Ok("aether-linux-x86_64-musl.tar.gz");
        }
        if cfg!(target_arch = "aarch64") {
            return Ok("aether-linux-aarch64-musl.tar.gz");
        }
        if cfg!(target_arch = "arm") {
            return Ok("aether-linux-armv7-musl.tar.gz");
        }
    }
    Err(format!(
        "There is no official Aether build for {} {}. Build it from source and use a custom \
         binary path in Setup.",
        std::env::consts::OS,
        std::env::consts::ARCH
    ))
}

fn emit_progress(app: &AppHandle, phase: &'static str, downloaded: u64, total: u64) {
    let _ = app.emit(
        "download-progress",
        DownloadProgress {
            phase,
            downloaded,
            total,
        },
    );
}

struct DownloadGuard;

impl DownloadGuard {
    fn acquire() -> Result<Self, String> {
        DOWNLOADING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| Self)
            .map_err(|_| "A download is already running.".to_string())
    }
}

impl Drop for DownloadGuard {
    fn drop(&mut self) {
        DOWNLOADING.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("aether-client-binary-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The release archive unpacks to a folder holding the engine, `pt/` and `LICENSES/`.
    /// Installing used to copy the engine alone, leaving `--handshake-via` without its
    /// transport. This pins the whole payload down.
    #[test]
    #[ignore = "needs AETHER_TEST_ARCHIVE pointing at a real release archive"]
    fn installs_a_real_release_archive() {
        let archive = PathBuf::from(std::env::var("AETHER_TEST_ARCHIVE").unwrap());
        let root = scratch("real");
        let extract = root.join("extract");
        let target = root.join("bin");
        let installed = install_from_archive(&archive, &extract, &target).unwrap();
        assert!(installed.is_file());
        assert!(target.join("pt").join("psiphon-tunnel-core").is_file());
        assert!(target.join("pt").join("lyrebird").is_file());
        println!("installed into {}", target.display());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_install_without_transports_is_recognized_as_stale() {
        let root = scratch("stale-check");
        let engine = root.join(bin_name());
        fs::write(&engine, b"engine").unwrap();
        assert!(!has_transports(&engine));

        let transport = if cfg!(windows) {
            "psiphon-tunnel-core.exe"
        } else {
            "psiphon-tunnel-core"
        };
        fs::write(root.join(transport), b"psiphon").unwrap();
        assert!(has_transports(&engine));

        let nested = scratch("stale-check-nested");
        let engine = nested.join(bin_name());
        fs::write(&engine, b"engine").unwrap();
        fs::create_dir_all(nested.join("pt")).unwrap();
        fs::write(nested.join("pt").join(transport), b"psiphon").unwrap();
        assert!(has_transports(&engine));

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&nested);
    }

    #[test]
    fn installs_the_transports_beside_the_engine() {
        let root = scratch("payload");
        let extract = root.join("extract").join("aether-macos-arm64");
        fs::create_dir_all(extract.join("pt")).unwrap();
        fs::create_dir_all(extract.join("LICENSES")).unwrap();
        fs::write(extract.join(bin_name()), b"engine").unwrap();
        fs::write(extract.join("pt").join("psiphon-tunnel-core"), b"psiphon").unwrap();
        fs::write(extract.join("pt").join("lyrebird"), b"lyrebird").unwrap();
        fs::write(extract.join("LICENSES").join("psiphon.txt"), b"notice").unwrap();

        let target = root.join("bin");
        let installed = install_payload(&extract, &target).unwrap();

        assert_eq!(installed, target.join(bin_name()));
        assert!(target.join(bin_name()).is_file());
        assert!(target.join("pt").join("psiphon-tunnel-core").is_file());
        assert!(target.join("pt").join("lyrebird").is_file());
        assert!(target.join("LICENSES").join("psiphon.txt").is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o111;
            assert_ne!(mode(target.join(bin_name())), 0);
            assert_ne!(mode(target.join("pt").join("psiphon-tunnel-core")), 0);
        }

        let _ = fs::remove_dir_all(&root);
    }

    /// A reinstall must not leave a transport from the previous release behind.
    #[test]
    fn reinstalling_replaces_the_previous_folder() {
        let root = scratch("reinstall");
        let target = root.join("bin");
        fs::create_dir_all(target.join("pt")).unwrap();
        fs::write(target.join("pt").join("stale-transport"), b"old").unwrap();

        let extract = root.join("extract");
        fs::create_dir_all(extract.join("pt")).unwrap();
        fs::write(extract.join(bin_name()), b"engine").unwrap();
        fs::write(extract.join("pt").join("psiphon-tunnel-core"), b"psiphon").unwrap();

        install_payload(&extract, &target).unwrap();

        assert!(!target.join("pt").join("stale-transport").exists());
        assert!(target.join("pt").join("psiphon-tunnel-core").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_nested_payload_folder_is_detected() {
        let root = scratch("nested");
        let extract = root.join("extract");
        let nested = extract.join("release").join("aether");
        fs::create_dir_all(nested.join("pt")).unwrap();
        fs::write(nested.join(bin_name()), b"engine").unwrap();
        fs::write(nested.join("pt").join("psiphon-tunnel-core"), b"psiphon").unwrap();

        let target = root.join("bin");
        install_payload(&extract, &target).unwrap();

        assert!(target.join(bin_name()).is_file());
        assert!(target.join("pt").join("psiphon-tunnel-core").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_archive_without_the_engine_installs_nothing() {
        let root = scratch("empty");
        let extract = root.join("extract");
        fs::create_dir_all(extract.join("pt")).unwrap();
        fs::write(extract.join("pt").join("psiphon-tunnel-core"), b"psiphon").unwrap();

        let target = root.join("bin");
        let error = install_payload(&extract, &target).unwrap_err();
        assert!(error.contains(bin_name()));
        assert!(!target.join(bin_name()).exists());

        let _ = fs::remove_dir_all(&root);
    }
}
