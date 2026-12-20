//! System-wide routing.
//!
//! Aether is a SOCKS5 proxy, so by itself it only carries the apps that were told to use it.
//! This module adds a TUN front end: sing-box opens a virtual interface, takes the default
//! route, and hands every connection to the Aether proxy. Aether keeps working as it always
//! did; nothing in the engine is changed.
//!
//! Taking the default route needs administrator rights, so the bridge runs under a small
//! supervisor that is launched once with elevation. The supervisor follows two signals that
//! need no second password: a stop file next to it, and the life of the client process.

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use futures_util::StreamExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncWriteExt;

use crate::binary;
use crate::fields;

/// Pinned: the configuration below is written for this release, and the interface and DNS
/// options keep changing between minor versions. Updating the pin means re-checking it.
const SING_BOX_TAG: &str = "v1.14.9";
const SING_BOX_RELEASE_API: &str =
    "https://api.github.com/repos/SagerNet/sing-box/releases/tags/v1.14.9";
#[cfg_attr(not(windows), allow(dead_code))]
const WINTUN_URL: &str = "https://www.wintun.net/builds/wintun-0.14.1.zip";
#[cfg_attr(not(windows), allow(dead_code))]
const WINTUN_SHA: &str = "07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51";

const TUN_ADDRESS: &[&str] = &["172.19.0.1/30", "fdfe:dcba:9876::1/126"];
const TUN_MTU: u32 = 9000;

/// How long the system may sit on the administrator prompt before the request is dropped.
/// It is generous on purpose; it exists so an unanswered prompt cannot hang the interface
/// forever.
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(180);

static TUN_BUSY: AtomicBool = AtomicBool::new(false);
/// The per-app description for the bridge that is currently running, so the status readout
/// matches the mode it was launched with.
static ACTIVE_ROUTING: Mutex<Option<String>> = Mutex::new(None);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunStatus {
    /// This build knows how to route the system on this platform.
    pub supported: bool,
    /// The bridge is downloaded and runs.
    pub installed: bool,
    /// The bridge is taking the default route now.
    pub active: bool,
    pub detail: String,
    pub version: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Progress {
    detail: String,
}

fn emit(app: &AppHandle, detail: impl Into<String>) {
    let _ = app.emit(
        "tun-progress",
        Progress {
            detail: detail.into(),
        },
    );
}

pub fn supported() -> bool {
    cfg!(any(
        target_os = "macos",
        target_os = "linux",
        target_os = "windows"
    ))
}

fn tun_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not find the app data folder: {error}"))?
        .join("tun");
    fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;
    Ok(dir)
}

fn bridge_name() -> &'static str {
    if cfg!(windows) {
        "sing-box.exe"
    } else {
        "sing-box"
    }
}

fn bridge_path(dir: &Path) -> PathBuf {
    dir.join(bridge_name())
}

fn pid_path(dir: &Path) -> PathBuf {
    dir.join("sing-box.pid")
}

fn stop_path(dir: &Path) -> PathBuf {
    dir.join("stop")
}

fn config_path(dir: &Path) -> PathBuf {
    dir.join("config.json")
}

fn log_path(dir: &Path) -> PathBuf {
    dir.join("sing-box.log")
}

fn is_loopback(addr: SocketAddr) -> bool {
    addr.ip().is_loopback() || addr.ip().is_unspecified()
}

/// The proxy address sing-box dials. An unspecified bind listens on every interface; the
/// bridge is local, so it always talks to the loopback address of that port.
fn proxy_address(addr: SocketAddr) -> (String, u16) {
    let host = if addr.ip().is_unspecified() || addr.ip().is_loopback() {
        "127.0.0.1".to_string()
    } else {
        addr.ip().to_string()
    };
    (host, addr.port())
}

fn config(
    socks: SocketAddr,
    engine: &Path,
    routing: &crate::apps::SplitRouting,
) -> serde_json::Value {
    let (host, port) = proxy_address(socks);
    let engine_path = engine.display().to_string();
    let names = if routing.mode == crate::apps::ROUTING_ALL {
        Vec::new()
    } else {
        crate::apps::route_process_names(&routing.apps)
    };

    let mut rules = vec![
        // Sniffing identifies the protocol of each connection before routing it.
        serde_json::json!({ "action": "sniff" }),
        // The engine keeps its own path to the network. Routing its packets back into
        // the tunnel would send every connection around a loop.
        serde_json::json!({
            "process_path": [engine_path],
            "action": "route",
            "outbound": "direct"
        }),
        serde_json::json!({
            "process_name": ["aether", "aether.exe"],
            "action": "route",
            "outbound": "direct"
        }),
        // Local networks stay reachable, and loopback never enters the tunnel.
        serde_json::json!({ "ip_is_private": true, "action": "route", "outbound": "direct" }),
    ];
    let mut dns_rules: Vec<serde_json::Value> = Vec::new();
    let route_final;
    let dns_final;

    if names.is_empty() {
        route_final = "proxy";
        dns_final = "remote";
    } else if routing.mode == crate::apps::ROUTING_ONLY {
        // Only the chosen apps enter the tunnel; every other app, and its DNS, stays direct.
        rules.push(serde_json::json!({
            "process_name": names,
            "action": "route",
            "outbound": "proxy"
        }));
        dns_rules.push(serde_json::json!({
            "process_name": names,
            "action": "route",
            "server": "remote"
        }));
        route_final = "direct";
        dns_final = "local";
    } else {
        // The chosen apps skip the tunnel and resolve DNS locally; everything else is proxied.
        rules.push(serde_json::json!({
            "process_name": names,
            "action": "route",
            "outbound": "direct"
        }));
        dns_rules.push(serde_json::json!({
            "process_name": names,
            "action": "route",
            "server": "local"
        }));
        route_final = "proxy";
        dns_final = "remote";
    }

    let dns = if dns_rules.is_empty() {
        serde_json::json!({
            "servers": [
                { "type": "https", "tag": "remote", "server": "1.1.1.1", "detour": "proxy" },
                { "type": "local", "tag": "local" }
            ],
            "final": dns_final
        })
    } else {
        serde_json::json!({
            "servers": [
                { "type": "https", "tag": "remote", "server": "1.1.1.1", "detour": "proxy" },
                { "type": "local", "tag": "local" }
            ],
            "rules": dns_rules,
            "final": dns_final
        })
    };

    serde_json::json!({
        "log": { "level": "warn", "timestamp": true },
        "dns": dns,
        "inbounds": [
            {
                "type": "tun",
                "tag": "tun-in",
                "address": TUN_ADDRESS,
                "mtu": TUN_MTU,
                "auto_route": true,
                "strict_route": true,
                "dns_mode": "hijack"
            }
        ],
        "outbounds": [
            {
                "type": "socks",
                "tag": "proxy",
                "server": host,
                "server_port": port,
                "version": "5"
            },
            { "type": "direct", "tag": "direct" }
        ],
        "route": {
            "rules": rules,
            "final": route_final,
            "default_domain_resolver": "local",
            "auto_detect_interface": true
        }
    })
}

/// Read the status without touching anything privileged.
pub fn status(app: &AppHandle) -> TunStatus {
    if !supported() {
        return TunStatus {
            supported: false,
            installed: false,
            active: false,
            detail: format!(
                "System-wide routing is not available on {}.",
                std::env::consts::OS
            ),
            version: None,
        };
    }
    let Ok(dir) = tun_dir(app) else {
        return TunStatus {
            supported: true,
            installed: false,
            active: false,
            detail: "The app data folder is not readable.".to_string(),
            version: None,
        };
    };

    let bridge = bridge_path(&dir);
    let version = known_version(&bridge);
    let installed = version.is_some();

    let (active, detail) = match running_pid(&dir) {
        Some(pid) if stop_path(&dir).exists() => {
            (true, format!("Taking the routes back (process {pid})."))
        }
        Some(_) => (
            true,
            ACTIVE_ROUTING
                .lock()
                .ok()
                .and_then(|detail| detail.clone())
                .unwrap_or_else(|| {
                    "Every app uses the tunnel. Local networks stay direct.".to_string()
                }),
        ),
        None => (
            false,
            if installed {
                "Off. Apps use the tunnel only when you point them at the proxy.".to_string()
            } else {
                "Off. Turning this on installs the bridge once, then asks for administrator \
                 rights."
                    .to_string()
            },
        ),
    };

    TunStatus {
        supported: true,
        installed,
        active,
        detail,
        version,
    }
}

fn path_version(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let mut command = Command::new(path);
    command.arg("version").stdin(Stdio::null());
    let output = crate::no_console(&mut command).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let mut text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    }
    text.lines().next().map(|line| line.to_string())
}

/// The bridge is asked for its version on every status read, and leaving a tunnel makes the
/// interface read the status several times while the routes come back. One probe per
/// installed file is enough; a failed probe is retried rather than remembered.
static VERSION: Mutex<Option<(PathBuf, Option<SystemTime>, String)>> = Mutex::new(None);

fn known_version(path: &Path) -> Option<String> {
    let stamp = fs::metadata(path).and_then(|meta| meta.modified()).ok();
    if let Ok(cache) = VERSION.lock() {
        if let Some((known, known_stamp, version)) = cache.as_ref() {
            if known == path && known_stamp == &stamp {
                return Some(version.clone());
            }
        }
    }
    let version = path_version(path)?;
    if let Ok(mut cache) = VERSION.lock() {
        *cache = Some((path.to_path_buf(), stamp, version.clone()));
    }
    Some(version)
}

/// Pid from the file when that process still exists. A root process answers EPERM to a
/// plain signal, which still proves it is alive.
fn running_pid(dir: &Path) -> Option<u32> {
    let raw = fs::read_to_string(pid_path(dir)).ok()?;
    let pid: u32 = raw.trim().parse().ok()?;
    if pid == 0 {
        return None;
    }
    #[cfg(unix)]
    {
        let result = unsafe { libc::kill(pid as i32, 0) };
        if result == 0 {
            return Some(pid);
        }
        let alive = std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if alive {
            Some(pid)
        } else {
            None
        }
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("tasklist");
        command.args(["/FI", &format!("PID eq {pid}"), "/NH"]);
        let output = crate::no_console(&mut command).output().ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        if text.contains(&pid.to_string()) {
            Some(pid)
        } else {
            None
        }
    }
}

/// Whether a system-routing change is already in progress, including a pending administrator
/// prompt. Auto check consults this so it cannot start while the bridge is being claimed.
#[cfg(not(target_os = "android"))]
pub(crate) fn is_busy() -> bool {
    TUN_BUSY.load(Ordering::SeqCst)
}

/// Turn system routing on. The engine has to be up, because the tunnel is the only way out.
pub async fn start(
    app: &AppHandle,
    settings: &fields::Settings,
    binary_path: Option<&str>,
    routing: Option<&crate::VpnRouting>,
) -> Result<TunStatus, String> {
    let choice = routing.cloned().unwrap_or_default();
    let split = crate::apps::normalize_routing(&choice)?;
    // Claim the routing change while holding the shared start gate so an automatic check
    // cannot start between the "is a check running?" test and the claim.
    let _guard = {
        let _gate = crate::START_GATE
            .lock()
            .map_err(|_| "Internal state error.".to_string())?;
        if crate::auto_check::is_active() {
            return Err(
                "A connection check is running. Stop it before changing system routing.".into(),
            );
        }
        Busy::acquire()?
    };

    if !supported() {
        return Err(format!(
            "System-wide routing is not available on {}.",
            std::env::consts::OS
        ));
    }
    if !crate::tunnel::is_running(app) {
        return Err("Start the tunnel first, then send the system through it.".into());
    }

    let socks = fields::socks_addr(settings)?;
    if !is_loopback(socks) {
        return Err(format!(
            "{socks} is not a loopback address. System routing talks to the proxy over the \
             loopback interface, so set the bind address to 127.0.0.1 on the Connection view."
        ));
    }

    let engine = binary::resolve(app, binary_path).ok_or_else(|| {
        "The engine is not installed, so there is no tunnel to route into.".to_string()
    })?;

    let dir = tun_dir(app)?;
    let current = status(app);
    if current.active {
        return Ok(current);
    }

    emit(app, "Checking the bridge");
    let bridge = ensure_installed(app, &dir).await?;

    let document = config(socks, &engine.path, &split);
    let text = serde_json::to_string_pretty(&document)
        .map_err(|error| format!("Could not write the bridge configuration: {error}"))?;
    let cfg = config_path(&dir);
    fs::write(&cfg, text).map_err(|error| format!("Could not write {}: {error}", cfg.display()))?;

    emit(app, "Checking the routing configuration");
    check_config(&bridge, &cfg)?;

    let _ = fs::remove_file(stop_path(&dir));
    let _ = fs::remove_file(pid_path(&dir));
    let log = log_path(&dir);
    let _ = fs::write(&log, b"");

    if let Ok(mut detail) = ACTIVE_ROUTING.lock() {
        *detail = Some(routing_detail(&split));
    }

    emit(app, "Waiting for your permission");
    // The password dialog and the first two seconds of the bridge are blocking work.
    let dir_for_task = dir.clone();
    let app_for_task = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        launch_supervisor(&dir_for_task)?;
        emit(&app_for_task, "Starting the bridge");
        wait_until_running(&app_for_task, &dir_for_task)
    })
    .await;
    match result {
        Ok(Ok(status)) => Ok(status),
        Ok(Err(error)) => {
            clear_active_routing();
            Err(error)
        }
        Err(error) => {
            clear_active_routing();
            Err(format!("The launch task failed: {error}"))
        }
    }
}

fn routing_detail(routing: &crate::apps::SplitRouting) -> String {
    let selected = routing.apps.len();
    match routing.mode.as_str() {
        crate::apps::ROUTING_ONLY if selected > 0 => format!(
            "Only {selected} selected app{} use{} the tunnel. Local networks stay direct.",
            if selected == 1 { "" } else { "s" },
            if selected == 1 { "s" } else { "" },
        ),
        crate::apps::ROUTING_EXCEPT if selected > 0 => format!(
            "{selected} selected app{} bypass{} the tunnel. Local networks stay direct.",
            if selected == 1 { "" } else { "s" },
            if selected == 1 { "es" } else { "" },
        ),
        _ => "Every app uses the tunnel. Local networks stay direct.".to_string(),
    }
}

fn clear_active_routing() {
    if let Ok(mut detail) = ACTIVE_ROUTING.lock() {
        *detail = None;
    }
}

/// Turn system routing off. The supervisor sees the stop file and takes the bridge down,
/// which restores the routes sing-box added.
pub fn stop(app: &AppHandle) -> Result<TunStatus, String> {
    let dir = tun_dir(app)?;
    if running_pid(&dir).is_none() {
        let _ = fs::remove_file(stop_path(&dir));
        clear_active_routing();
        return Ok(status(app));
    }

    emit(app, "Taking the routes back");
    fs::write(stop_path(&dir), b"stop")
        .map_err(|error| format!("Could not ask the bridge to stop: {error}"))?;

    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        if running_pid(&dir).is_none() {
            let _ = fs::remove_file(pid_path(&dir));
            clear_active_routing();
            return Ok(status(app));
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    Err(
        "The bridge did not stop in time. Restart the client, or run `sing-box` once as \
         administrator to let it restore the routes."
            .into(),
    )
}

/// Best effort, from paths that cannot report an error: tunnel exit and app shutdown.
pub fn stop_quiet(app: &AppHandle) {
    if !supported() {
        return;
    }
    let Ok(dir) = tun_dir(app) else {
        return;
    };
    if running_pid(&dir).is_some() {
        let _ = fs::write(stop_path(&dir), b"stop");
    }
}

fn wait_until_running(app: &AppHandle, dir: &Path) -> Result<TunStatus, String> {
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut seen_at: Option<Instant> = None;

    while Instant::now() < deadline {
        if log_has_fatal(dir) {
            let _ = fs::remove_file(pid_path(dir));
            return Err(match log_tail(dir, 8) {
                Some(tail) => format!("The bridge could not start.\n{tail}"),
                None => "The bridge could not start.".to_string(),
            });
        }

        match running_pid(dir) {
            Some(_) => {
                let first = *seen_at.get_or_insert_with(Instant::now);
                // The interface is configured before the process settles; a fatal error
                // takes it down within the first moment. A short pause separates the two.
                if first.elapsed() >= Duration::from_secs(2)
                    || log_contains(dir, "sing-box started")
                    || log_contains(dir, "started service")
                {
                    return Ok(status(app));
                }
            }
            None if seen_at.is_some() => {
                let _ = fs::remove_file(pid_path(dir));
                return Err(match log_tail(dir, 8) {
                    Some(tail) => format!("The bridge stopped while starting.\n{tail}"),
                    None => "The bridge stopped while starting.".to_string(),
                });
            }
            None => {}
        }

        std::thread::sleep(Duration::from_millis(250));
    }

    if running_pid(dir).is_some() {
        return Ok(status(app));
    }
    let _ = fs::remove_file(pid_path(dir));
    match log_tail(dir, 8) {
        Some(tail) => Err(format!(
            "The bridge did not start within 25 seconds. This is the end of its log:\n{tail}"
        )),
        None => Err(
            "The bridge did not start. The password prompt may have been refused, \
                     or the system blocked the interface."
                .into(),
        ),
    }
}

fn log_has_fatal(dir: &Path) -> bool {
    #[allow(unused_mut)]
    let mut text = fs::read_to_string(log_path(dir)).unwrap_or_default();
    #[cfg(windows)]
    {
        if let Ok(more) = fs::read_to_string(dir.join("sing-box.err.log")) {
            text.push_str(&more);
        }
    }
    text.contains("FATAL") || text.contains("panic:")
}

fn log_contains(dir: &Path, needle: &str) -> bool {
    fs::read_to_string(log_path(dir))
        .map(|text| text.contains(needle))
        .unwrap_or(false)
}

fn log_tail(dir: &Path, lines: usize) -> Option<String> {
    #[allow(unused_mut)]
    let mut text = fs::read_to_string(log_path(dir)).unwrap_or_default();
    #[cfg(windows)]
    {
        if let Ok(more) = fs::read_to_string(dir.join("sing-box.err.log")) {
            text.push_str(&more);
        }
    }
    let all: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if all.is_empty() {
        return None;
    }
    let start = all.len().saturating_sub(lines);
    Some(all[start..].join("\n"))
}

fn check_config(bridge: &Path, cfg: &Path) -> Result<(), String> {
    let output = Command::new(bridge)
        .args(["check", "-c"])
        .arg(cfg)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Could not run {}: {error}", bridge.display()))?;
    if output.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(format!(
        "The bridge rejected its configuration.\n{}",
        if text.is_empty() {
            "No message was given."
        } else {
            &text
        }
    ))
}

// ---------------------------------------------------------------- installing the bridge

fn asset_name() -> Result<&'static str, String> {
    if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            return Ok("sing-box-1.14.9-darwin-arm64.tar.gz");
        }
        if cfg!(target_arch = "x86_64") {
            // The regular build is stamped for a very recent macOS; the legacy one still
            // runs on the Intel releases this app supports.
            return Ok("sing-box-1.14.9-darwin-amd64-legacy-macos-10.13.tar.gz");
        }
    }
    if cfg!(target_os = "windows") {
        if cfg!(target_arch = "x86_64") {
            return Ok("sing-box-1.14.9-windows-amd64.zip");
        }
        if cfg!(target_arch = "aarch64") {
            return Ok("sing-box-1.14.9-windows-arm64.zip");
        }
    }
    if cfg!(target_os = "linux") {
        if cfg!(target_arch = "x86_64") {
            // Static musl build: one file that runs on glibc and musl distributions alike.
            return Ok("sing-box-1.14.9-linux-amd64-musl.tar.gz");
        }
        if cfg!(target_arch = "aarch64") {
            return Ok("sing-box-1.14.9-linux-arm64-musl.tar.gz");
        }
    }
    Err(format!(
        "There is no bridge build for {} {}. System-wide routing is off; the proxy still \
         works.",
        std::env::consts::OS,
        std::env::consts::ARCH
    ))
}

async fn ensure_installed(app: &AppHandle, dir: &Path) -> Result<PathBuf, String> {
    let bridge = bridge_path(dir);
    if path_version(&bridge).is_some() {
        return Ok(bridge);
    }

    let wanted = asset_name()?;
    emit(app, "Looking up the bridge");
    let client = binary::api_client()?;
    let response = client
        .get(SING_BOX_RELEASE_API)
        .send()
        .await
        .map_err(|error| format!("Could not reach GitHub: {error}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "GitHub answered {status} while looking for the bridge."
        ));
    }
    let release: serde_json::Value = serde_json::from_str(&body)
        .map_err(|error| format!("GitHub sent an unreadable reply: {error}"))?;
    let asset = release["assets"]
        .as_array()
        .and_then(|assets| {
            assets
                .iter()
                .find(|asset| asset["name"].as_str() == Some(wanted))
        })
        .ok_or_else(|| format!("Release {SING_BOX_TAG} has no {wanted}."))?;

    let url = asset["browser_download_url"]
        .as_str()
        .ok_or("The bridge asset has no download URL.")?;
    let total = asset["size"].as_u64().unwrap_or(0);
    let expected = binary::expected_sha(asset, url).await?;

    let archive = dir.join(wanted);
    let _ = fs::remove_file(&archive);
    emit(app, "Downloading the bridge");

    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("The bridge download failed: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("GitHub answered {status} for the bridge download."));
    }
    let mut file = tokio::fs::File::create(&archive)
        .await
        .map_err(|error| format!("Could not create {}: {error}", archive.display()))?;
    let mut stream = response.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| format!("The bridge download stopped: {error}"))?;
        file.write_all(&chunk)
            .await
            .map_err(|error| format!("Could not write the bridge: {error}"))?;
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(200) {
            last_emit = Instant::now();
            emit(
                app,
                format!(
                    "Downloading the bridge, {} of {}",
                    human(downloaded),
                    human(total)
                ),
            );
        }
    }
    file.flush()
        .await
        .map_err(|error| format!("Could not finish the bridge download: {error}"))?;
    drop(file);

    emit(app, "Checking the bridge checksum");
    let to_hash = archive.clone();
    let actual = tauri::async_runtime::spawn_blocking(move || binary::sha256_file(&to_hash))
        .await
        .map_err(|error| format!("The checksum task failed: {error}"))??;
    if !actual.eq_ignore_ascii_case(&expected) {
        let _ = fs::remove_file(&archive);
        return Err(
            "The bridge download did not match its published checksum and was discarded.".into(),
        );
    }

    emit(app, "Installing the bridge");
    let unpack = dir.join("unpack");
    let _ = fs::remove_dir_all(&unpack);
    let archive_for_task = archive.clone();
    let unpack_for_task = unpack.clone();
    let wanted_name = bridge_name();
    let found = tauri::async_runtime::spawn_blocking(move || {
        extract(&archive_for_task, &unpack_for_task)?;
        find_named(&unpack_for_task, wanted_name)
            .ok_or_else(|| format!("The bridge archive did not contain {wanted_name}."))
    })
    .await
    .map_err(|error| format!("The install task failed: {error}"))??;

    let installed = bridge.clone();
    fs::copy(&found, &installed)
        .map_err(|error| format!("Could not install {}: {error}", installed.display()))?;
    make_executable(&installed)?;
    copy_auxiliary_dlls(&found, dir)?;
    let _ = fs::remove_file(&archive);
    let _ = fs::remove_dir_all(&unpack);

    #[cfg(windows)]
    ensure_wintun(app, dir).await?;

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("xattr")
            .args(["-dr", "com.apple.quarantine"])
            .arg(dir)
            .status();
    }

    if path_version(&installed).is_none() {
        return Err(
            "The bridge was installed but does not run. On macOS, allow it in System Settings \
             under Privacy & Security, then try again."
                .into(),
        );
    }
    Ok(installed)
}

/// Windows builds load libcronet.dll from beside the executable. The tar builds ship none,
/// so this is a no-op there.
fn copy_auxiliary_dlls(found: &Path, dir: &Path) -> Result<(), String> {
    let Some(parent) = found.parent() else {
        return Ok(());
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_dll = path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("dll"));
        if !path.is_file() || !is_dll {
            continue;
        }
        let target = dir.join(entry.file_name());
        fs::copy(&path, &target)
            .map_err(|error| format!("Could not install {}: {error}", target.display()))?;
    }
    Ok(())
}

fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    fs::create_dir_all(into)
        .map_err(|error| format!("Could not create {}: {error}", into.display()))?;
    let flag = if archive
        .file_name()
        .and_then(|value| value.to_str())
        .map(|name| name.ends_with(".zip"))
        .unwrap_or(false)
    {
        "-xf"
    } else {
        "-xzf"
    };
    let output = Command::new("tar")
        .arg(flag)
        .arg(archive)
        .arg("-C")
        .arg(into)
        .output()
        .map_err(|error| format!("Could not run tar: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Could not unpack the bridge: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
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

fn make_executable(path: &Path) -> Result<(), String> {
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

#[cfg(windows)]
async fn ensure_wintun(app: &AppHandle, dir: &Path) -> Result<(), String> {
    let target = dir.join("wintun.dll");
    if target.is_file() {
        return Ok(());
    }
    emit(app, "Downloading the Windows network driver");
    let client = binary::api_client()?;
    let response = client
        .get(WINTUN_URL)
        .send()
        .await
        .map_err(|error| format!("Could not download the network driver: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "wintun.net answered {status} for the network driver."
        ));
    }
    let archive = dir.join("wintun.zip");
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("The network driver download stopped: {error}"))?;
    fs::write(&archive, &bytes)
        .map_err(|error| format!("Could not save the network driver: {error}"))?;

    use sha2::{Digest, Sha256};
    let actual = hex::encode(Sha256::digest(&bytes));
    if !actual.eq_ignore_ascii_case(WINTUN_SHA) {
        let _ = fs::remove_file(&archive);
        return Err(
            "The network driver download did not match its checksum and was discarded.".into(),
        );
    }

    let unpack = dir.join("wintun-unpack");
    let _ = fs::remove_dir_all(&unpack);
    extract(&archive, &unpack)?;
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    };
    let found = unpack
        .join("wintun")
        .join("bin")
        .join(arch)
        .join("wintun.dll");
    if !found.is_file() {
        return Err("The network driver archive did not contain wintun.dll.".into());
    }
    fs::copy(&found, &target).map_err(|error| format!("Could not install wintun.dll: {error}"))?;
    let _ = fs::remove_file(&archive);
    let _ = fs::remove_dir_all(&unpack);
    Ok(())
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

// ---------------------------------------------------------------- the elevated supervisor

#[cfg_attr(windows, allow(dead_code))]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn powershell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn applescript_string(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The bridge runs as a background child of this supervisor. The launcher has already put the
/// supervisor in its own session, so it must not detach again: macOS `nohup` exits without
/// running the command when its console detach fails, which is always the case for a process
/// that is already detached.
#[cfg(unix)]
fn supervisor_script(dir: &Path, gui_pid: u32) -> String {
    let dir = dir.display().to_string();
    format!(
        r#"#!/bin/sh
# Runs as administrator. Starts the bridge, then takes it down when the client asks or exits.
DIR={dir}
GUI={gui}
STOP="$DIR/stop"
PIDFILE="$DIR/sing-box.pid"
LOG="$DIR/sing-box.log"
say() {{ echo "[supervisor] $*" >> "$LOG"; }}
say "started as uid $(id -u), following client $GUI"
rm -f "$STOP"
if [ -f "$PIDFILE" ]; then
  old=$(cat "$PIDFILE" 2>/dev/null || true)
  if [ -n "$old" ]; then say "replacing bridge $old"; kill -TERM "$old" 2>/dev/null || true; fi
fi
# The launcher already detached this supervisor, so the bridge starts as a plain child.
"$DIR/sing-box" run -c "$DIR/config.json" >> "$LOG" 2>&1 </dev/null &
child=$!
echo "$child" > "$PIDFILE"
say "bridge process $child"
while kill -0 "$child" 2>/dev/null; do
  if [ -f "$STOP" ]; then say "stop requested"; break; fi
  kill -0 "$GUI" 2>/dev/null || {{ say "client $GUI is gone"; break; }}
  sleep 1
done
kill -TERM "$child" 2>/dev/null || true
n=0
while kill -0 "$child" 2>/dev/null && [ "$n" -lt 40 ]; do
  sleep 0.5
  n=$((n + 1))
done
kill -KILL "$child" 2>/dev/null || true
wait "$child" 2>/dev/null || true
rm -f "$PIDFILE"
say "bridge stopped"
"#,
        dir = shell_quote(&dir),
        gui = gui_pid
    )
}

/// The elevated shell that `do shell script` starts is cleaned up with all of its children
/// when it exits. `nohup` only ignores SIGHUP, so the supervisor has to move to a new
/// session first. Perl is always present on macOS and `setsid()` is the reliable way there.
#[cfg(target_os = "macos")]
fn macos_launcher_script(dir: &Path) -> String {
    let dir = dir.display().to_string();
    format!(
        r#"#!/bin/sh
# Runs as administrator. Hands the supervisor to its own session, then waits only until the
# bridge reports a process id. The admin shell may then exit without taking it down.
DIR={dir}
PIDFILE="$DIR/sing-box.pid"
rm -f "$PIDFILE"
/usr/bin/perl -MPOSIX -e '
  POSIX::setsid() or exit 1;
  open(STDIN, "<", "/dev/null") or exit 1;
  open(STDOUT, ">", "/dev/null") or exit 1;
  open(STDERR, ">", "/dev/null") or exit 1;
  chdir "/" or exit 1;
  exec @ARGV or exit 1;
' /bin/sh "$DIR/supervisor.sh" </dev/null >/dev/null 2>&1 &
i=0
while [ ! -f "$PIDFILE" ] && [ "$i" -lt 80 ]; do
  sleep 0.1
  i=$((i + 1))
done
if [ ! -f "$PIDFILE" ]; then
  echo "[launcher] the supervisor did not report a bridge" >> "$DIR/sing-box.log"
fi
exit 0
"#,
        dir = shell_quote(&dir)
    )
}

/// Linux launches under polkit, where `setsid` (util-linux) detaches the supervisor from the
/// caller. The fallback keeps the old nohup behaviour on systems without it.
#[cfg(all(unix, not(target_os = "macos")))]
fn linux_launcher_script(dir: &Path) -> String {
    let dir = dir.display().to_string();
    format!(
        r#"#!/bin/sh
# Runs as root through pkexec. Detach the supervisor before this shell exits.
DIR={dir}
PIDFILE="$DIR/sing-box.pid"
rm -f "$PIDFILE"
if command -v setsid >/dev/null 2>&1; then
  setsid /bin/sh "$DIR/supervisor.sh" </dev/null >/dev/null 2>&1 &
else
  nohup /bin/sh "$DIR/supervisor.sh" </dev/null >/dev/null 2>&1 &
fi
i=0
while [ ! -f "$PIDFILE" ] && [ "$i" -lt 80 ]; do
  sleep 0.1
  i=$((i + 1))
done
if [ ! -f "$PIDFILE" ]; then
  echo "[launcher] the supervisor did not report a bridge" >> "$DIR/sing-box.log"
fi
exit 0
"#,
        dir = shell_quote(&dir)
    )
}

#[cfg(windows)]
fn supervisor_script(dir: &Path, gui_pid: u32) -> String {
    let dir = dir.display().to_string();
    let dir_q = powershell_quote(&dir);
    format!(
        r#"$ErrorActionPreference = 'Stop'
$dir = {dir_q}
$gui = {gui}
$stop = Join-Path $dir 'stop'
Remove-Item -LiteralPath $stop -ErrorAction SilentlyContinue
$out = Join-Path $dir 'sing-box.log'
$err = Join-Path $dir 'sing-box.err.log'
# Start-Process joins an argument array with spaces without quoting, and the app data path
# contains spaces. One pre-quoted string keeps the configuration path intact.
$args = 'run -c "' + (Join-Path $dir 'config.json') + '"'
$p = Start-Process -FilePath (Join-Path $dir 'sing-box.exe') -ArgumentList $args -RedirectStandardOutput $out -RedirectStandardError $err -PassThru -WindowStyle Hidden
Set-Content -LiteralPath (Join-Path $dir 'sing-box.pid') -Value $p.Id
while (-not $p.HasExited) {{
  if (Test-Path -LiteralPath $stop) {{ break }}
  if (-not (Get-Process -Id $gui -ErrorAction SilentlyContinue)) {{ break }}
  Start-Sleep -Milliseconds 800
}}
if (-not $p.HasExited) {{ Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }}
Remove-Item -LiteralPath (Join-Path $dir 'sing-box.pid') -ErrorAction SilentlyContinue
"#,
        dir_q = dir_q,
        gui = gui_pid
    )
}

#[cfg(unix)]
fn launch_supervisor(dir: &Path) -> Result<(), String> {
    let script_path = dir.join("supervisor.sh");
    let script = supervisor_script(dir, std::process::id());
    fs::write(&script_path, script)
        .map_err(|error| format!("Could not write {}: {error}", script_path.display()))?;
    make_executable(&script_path)?;

    #[cfg(target_os = "macos")]
    {
        // The launcher detaches the supervisor into its own session, then returns. Asking it
        // to run `nohup … &` directly is not enough: the admin shell kills its children.
        let launcher = dir.join("launch.sh");
        fs::write(&launcher, macos_launcher_script(dir))
            .map_err(|error| format!("Could not write {}: {error}", launcher.display()))?;
        make_executable(&launcher)?;
        let command = format!("/bin/sh {}", shell_quote(&launcher.display().to_string()));
        let script = format!(
            "do shell script {} with administrator privileges",
            applescript_string(&command)
        );
        return run_privileged("osascript", &["-e", script.as_str()]);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let launcher = dir.join("launch.sh");
        fs::write(&launcher, linux_launcher_script(dir))
            .map_err(|error| format!("Could not write {}: {error}", launcher.display()))?;
        make_executable(&launcher)?;
        let launcher_arg = launcher.display().to_string();
        return run_privileged("pkexec", &["/bin/sh", launcher_arg.as_str()]).map_err(|error| {
            if error.contains("not available") {
                "System-wide routing needs pkexec, which this system does not have. Install \
                     polkit, or keep using the proxy."
                    .to_string()
            } else {
                error
            }
        });
    }
    #[allow(unreachable_code)]
    {
        Err("System-wide routing is not available on this platform.".into())
    }
}

/// Run a command that may show an administrator prompt. It waits for an answer, but never
/// forever: an unanswered dialog is turned into a clear error and the prompt is dismissed.
#[cfg_attr(windows, allow(dead_code))]
fn run_privileged(program: &str, args: &[&str]) -> Result<(), String> {
    use std::io::Read;

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!("{program} is not available: {error}")
            } else {
                format!("Could not ask for administrator rights: {error}")
            }
        })?;

    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });

    let deadline = Instant::now() + PERMISSION_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!(
                    "The administrator prompt was not answered within {} seconds, so nothing \
                     changed. Turn system traffic on again when you are ready.",
                    PERMISSION_TIMEOUT.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(120)),
            Err(error) => {
                let _ = reader.join();
                return Err(format!("Could not wait for administrator rights: {error}"));
            }
        }
    };

    let message = reader.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    Err(elevation_error(message.trim()))
}

#[cfg(windows)]
fn launch_supervisor(dir: &Path) -> Result<(), String> {
    let script_path = dir.join("supervisor.ps1");
    let script = supervisor_script(dir, std::process::id());
    fs::write(&script_path, script)
        .map_err(|error| format!("Could not write {}: {error}", script_path.display()))?;

    // powershell.exe parses its own command line with double quotes, so the path has to
    // keep them through the outer single-quoted argument.
    let script = script_path.display().to_string().replace('"', "\\\"");
    let inner = format!("-NoProfile -ExecutionPolicy Bypass -File \"{script}\"");
    let command = format!(
        "Start-Process -FilePath 'powershell.exe' -Verb RunAs -WindowStyle Hidden -ArgumentList {}",
        powershell_quote(&inner)
    );
    run_privileged(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &command],
    )
}

#[cfg_attr(windows, allow(dead_code))]
fn elevation_error(message: &str) -> String {
    let lower = message.to_ascii_lowercase();
    if lower.contains("user canceled") || lower.contains("-128") {
        return "Administrator rights were refused, so the system was left untouched.".into();
    }
    if message.is_empty() {
        return "The system did not grant administrator rights, so nothing changed.".into();
    }
    format!("The system did not grant administrator rights, so nothing changed.\n{message}")
}

struct Busy;

impl Busy {
    fn acquire() -> Result<Self, String> {
        TUN_BUSY
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| Self)
            .map_err(|_| "A system routing change is already running.".to_string())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        TUN_BUSY.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socks() -> SocketAddr {
        "127.0.0.1:1819".parse().unwrap()
    }

    #[test]
    fn windows_libraries_travel_with_the_bridge() {
        let root = std::env::temp_dir().join(format!("aether-tun-dll-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let unpack = root.join("unpack").join("sing-box-1.14.9-windows-amd64");
        fs::create_dir_all(&unpack).unwrap();
        fs::write(unpack.join("sing-box.exe"), b"exe").unwrap();
        fs::write(unpack.join("libcronet.dll"), b"dll").unwrap();
        fs::write(unpack.join("LICENSE"), b"license").unwrap();
        let target = root.join("bin");
        fs::create_dir_all(&target).unwrap();

        copy_auxiliary_dlls(&unpack.join("sing-box.exe"), &target).unwrap();

        assert!(target.join("libcronet.dll").is_file());
        assert!(!target.join("LICENSE").exists());
        let _ = fs::remove_dir_all(&root);
    }

    fn all_routing() -> crate::apps::SplitRouting {
        crate::apps::SplitRouting::all()
    }

    fn routing(mode: &str, apps: &[&str]) -> crate::apps::SplitRouting {
        crate::apps::SplitRouting {
            mode: mode.to_string(),
            apps: apps.iter().map(|app| app.to_string()).collect(),
        }
    }

    #[test]
    fn the_configuration_points_the_bridge_at_the_proxy() {
        let document = config(socks(), Path::new("/opt/aether"), &all_routing());
        assert_eq!(document["outbounds"][0]["type"], "socks");
        assert_eq!(document["outbounds"][0]["server"], "127.0.0.1");
        assert_eq!(document["outbounds"][0]["server_port"], 1819);
        assert_eq!(document["route"]["final"], "proxy");
        assert_eq!(document["dns"]["final"], "remote");
        assert_eq!(document["inbounds"][0]["auto_route"], true);
        assert_eq!(document["inbounds"][0]["dns_mode"], "hijack");
    }

    /// The engine's own packets must not re-enter the tunnel, or every connection loops.
    #[test]
    fn the_engine_is_routed_directly() {
        let document = config(socks(), Path::new("/opt/aether"), &all_routing());
        let rules = document["route"]["rules"].as_array().unwrap();
        let direct = rules.iter().any(|rule| {
            rule["outbound"] == "direct"
                && rule["process_path"]
                    .as_array()
                    .map(|paths| paths.iter().any(|path| path == "/opt/aether"))
                    .unwrap_or(false)
        });
        assert!(direct, "no rule sends the engine out directly: {rules:?}");
    }

    #[test]
    fn only_routing_proxies_the_chosen_processes_and_leaves_the_rest_direct() {
        let document = config(
            socks(),
            Path::new("/opt/aether"),
            &routing("only", &["aether-test-browser"]),
        );
        assert_eq!(document["route"]["final"], "direct");
        assert_eq!(document["dns"]["final"], "local");
        let rules = document["route"]["rules"].as_array().unwrap();
        let selected = rules.iter().any(|rule| {
            rule["outbound"] == "proxy"
                && rule["process_name"]
                    .as_array()
                    .map(|names| names.iter().any(|name| name == "aether-test-browser"))
                    .unwrap_or(false)
        });
        assert!(
            selected,
            "selected app is not routed through the proxy: {rules:?}"
        );
        let dns_rules = document["dns"]["rules"].as_array().unwrap();
        let dns_selected = dns_rules.iter().any(|rule| {
            rule["server"] == "remote"
                && rule["process_name"]
                    .as_array()
                    .map(|names| names.iter().any(|name| name == "aether-test-browser"))
                    .unwrap_or(false)
        });
        assert!(
            dns_selected,
            "selected app DNS is not remote: {dns_rules:?}"
        );
    }

    #[test]
    fn except_routing_sends_the_chosen_processes_direct_and_proxies_the_rest() {
        let document = config(
            socks(),
            Path::new("/opt/aether"),
            &routing("except", &["aether-test-browser"]),
        );
        assert_eq!(document["route"]["final"], "proxy");
        assert_eq!(document["dns"]["final"], "remote");
        let rules = document["route"]["rules"].as_array().unwrap();
        let bypass = rules.iter().any(|rule| {
            rule["outbound"] == "direct"
                && rule["process_name"]
                    .as_array()
                    .map(|names| names.iter().any(|name| name == "aether-test-browser"))
                    .unwrap_or(false)
        });
        assert!(bypass, "selected app is not sent direct: {rules:?}");
        let dns_rules = document["dns"]["rules"].as_array().unwrap();
        let dns_local = dns_rules.iter().any(|rule| {
            rule["server"] == "local"
                && rule["process_name"]
                    .as_array()
                    .map(|names| names.iter().any(|name| name == "aether-test-browser"))
                    .unwrap_or(false)
        });
        assert!(dns_local, "selected app DNS is not local: {dns_rules:?}");
    }

    #[test]
    fn invalid_only_routing_is_refused_before_any_state_changes() {
        let error = crate::apps::normalize_routing(&crate::VpnRouting {
            mode: "only".into(),
            packages: vec!["../bad".into()],
        })
        .unwrap_err();
        assert!(error.contains("at least one app"));
    }

    #[test]
    fn status_detail_matches_the_active_routing_mode() {
        assert_eq!(
            routing_detail(&all_routing()),
            "Every app uses the tunnel. Local networks stay direct."
        );
        assert!(routing_detail(&routing("only", &["browser"])).contains("Only 1 selected app uses"));
        assert!(routing_detail(&routing("except", &["browser", "mail"]))
            .contains("2 selected apps bypass"));
    }

    #[test]
    fn a_wildcard_bind_still_dials_loopback() {
        assert_eq!(
            proxy_address("0.0.0.0:1819".parse().unwrap()),
            ("127.0.0.1".to_string(), 1819)
        );
        assert_eq!(
            proxy_address("[::]:1819".parse().unwrap()),
            ("127.0.0.1".to_string(), 1819)
        );
        assert_eq!(
            proxy_address("127.0.0.1:9050".parse().unwrap()),
            ("127.0.0.1".to_string(), 9050)
        );
        assert_eq!(
            proxy_address("192.168.1.5:1819".parse().unwrap()),
            ("192.168.1.5".to_string(), 1819)
        );
    }

    #[test]
    fn only_loopback_and_wildcard_binds_can_be_routed() {
        assert!(is_loopback("127.0.0.1:1819".parse().unwrap()));
        assert!(is_loopback("[::1]:1819".parse().unwrap()));
        assert!(is_loopback("0.0.0.0:1819".parse().unwrap()));
        assert!(!is_loopback("192.168.1.5:1819".parse().unwrap()));
    }

    #[test]
    fn the_supervisor_quotes_paths_and_follows_the_client() {
        let dir = Path::new("/Users/me/Application Support/aether client's tun");
        let script = supervisor_script(dir, 4242);
        assert!(script.contains("4242"));
        assert!(script.contains("sing-box.pid"));
        assert!(script.contains("stop"));
        // Only the quoting is platform-specific; the separators depend on the host.
        #[cfg(unix)]
        {
            // A single quote in the path is closed, escaped, and opened again.
            assert!(script.contains("client'\\''s tun"));
            assert!(script.contains("kill -0 \"$GUI\""));
        }
        #[cfg(windows)]
        {
            // PowerShell keeps a literal path by doubling the single quote.
            assert!(script.contains("client''s tun"));
            assert!(script.contains("Get-Process -Id $gui"));
        }
    }

    /// The elevated shell is torn down with its children, so macOS has to hand the
    /// supervisor to a new session before asking for the password to be granted.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_launcher_detaches_and_reports_the_bridge() {
        let dir = Path::new("/Users/me/Application Support/aether client's tun");
        let script = macos_launcher_script(dir);
        assert!(script.contains("/usr/bin/perl"));
        assert!(script.contains("POSIX::setsid()"));
        assert!(script.contains("sing-box.pid"));
        assert!(script.contains("client'\\''s tun"));
        assert!(script.contains("supervisor.sh"));
    }

    /// Runs the launch and supervisor scripts for real (as this user, not as root). The
    /// bridge is a `sleep`, so this pins down the detach, the pid handover and the stop.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_launcher_leaves_a_working_supervisor() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("aether-launch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("tun");
        fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("sing-box");
        fs::write(&fake, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.join("config.json"), "{}").unwrap();

        let supervisor = dir.join("supervisor.sh");
        fs::write(&supervisor, supervisor_script(&dir, std::process::id())).unwrap();
        fs::set_permissions(&supervisor, fs::Permissions::from_mode(0o755)).unwrap();
        let launcher = dir.join("launch.sh");
        fs::write(&launcher, macos_launcher_script(&dir)).unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();

        let status = Command::new("sh").arg(&launcher).status().unwrap();
        assert!(status.success(), "the launcher failed");

        let deadline = Instant::now() + Duration::from_secs(4);
        while running_pid(&dir).is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            running_pid(&dir).is_some(),
            "the launcher did not leave a supervisor behind"
        );

        fs::write(dir.join("stop"), "stop").unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while running_pid(&dir).is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            running_pid(&dir).is_none(),
            "the supervisor ignored the stop file"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn the_linux_launcher_uses_setsid_when_it_exists() {
        let script = linux_launcher_script(Path::new("/tmp/tun"));
        assert!(script.contains("command -v setsid"));
        assert!(script.contains("nohup"));
        assert!(script.contains("sing-box.pid"));
    }

    /// Lifecycle lines go into the same log the interface reads, so a bridge that never
    /// starts explains itself instead of leaving an empty file.
    #[cfg(unix)]
    #[test]
    fn the_supervisor_reports_what_it_is_doing() {
        let script = supervisor_script(Path::new("/tmp/tun"), 7);
        assert!(script.contains("\"[supervisor] $*\""));
        assert!(script.contains("bridge process $child"));
        assert!(script.contains("bridge stopped"));
        // The launcher detaches the supervisor, and macOS `nohup` refuses to run a command
        // that is already detached, so the bridge must be a plain background child.
        assert!(script.contains("\"$DIR/sing-box\" run"));
        assert!(!script.contains("nohup"));
    }

    #[test]
    #[ignore = "needs AETHER_TEST_BRIDGE_ARCHIVE pointing at a real sing-box archive"]
    fn installs_a_real_bridge_archive_and_checks_the_configuration() {
        let archive = PathBuf::from(std::env::var("AETHER_TEST_BRIDGE_ARCHIVE").unwrap());
        let root = std::env::temp_dir().join(format!("aether-bridge-real-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let unpack = root.join("unpack");

        extract(&archive, &unpack).unwrap();
        let found = find_named(&unpack, bridge_name()).expect("the bridge is missing");
        let target = root.join(bridge_name());
        fs::copy(&found, &target).unwrap();
        make_executable(&target).unwrap();

        let version = path_version(&target).expect("the bridge did not run");
        assert!(version.contains("1.14.9"), "{version}");

        let cfg = root.join("config.json");
        fs::write(
            &cfg,
            serde_json::to_string_pretty(&config(
                socks(),
                Path::new("/opt/aether"),
                &all_routing(),
            ))
            .unwrap(),
        )
        .unwrap();
        check_config(&target, &cfg).expect("the bridge rejected the configuration");

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "runs the supervisor script for a few seconds"]
    fn the_supervisor_stops_when_the_stop_file_appears() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("aether-tun-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("tun");
        fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("sing-box");
        fs::write(&fake, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.join("config.json"), "{}").unwrap();

        let script = dir.join("supervisor.sh");
        fs::write(&script, supervisor_script(&dir, std::process::id())).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let mut runner = Command::new("sh").arg(&script).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while running_pid(&dir).is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(running_pid(&dir).is_some(), "the bridge was not started");

        fs::write(dir.join("stop"), "stop").unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while running_pid(&dir).is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = runner.wait();
        assert!(
            running_pid(&dir).is_none(),
            "the bridge survived the stop file"
        );
        assert!(!pid_path(&dir).exists(), "the pid file was left behind");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn small_sizes_read_as_bytes() {
        assert_eq!(human(512), "512 B");
        assert_eq!(human(29 * 1024 * 1024), "29.0 MiB");
    }
}
