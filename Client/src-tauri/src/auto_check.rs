//! Tests every Aether connection method with a real HTTPS request and reports the command
//! line that carried it.
//!
//! Every platform runs each candidate as its own child process with its own `AETHER_*`
//! environment, identity-file copies and free loopback SOCKS port, so all methods can start
//! together and the app stays usable. On Android that child is the bundled
//! `libaether_engine.so` helper; on desktop it is the installed engine binary. The probe is
//! the same Cloudflare trace check as the Run screen's Check route.

use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::fields::{self, Field, Kind, Settings};

/// How long one candidate gets to reach a serving SOCKS5 listener.
const STARTUP_WAIT: Duration = Duration::from_secs(75);

#[derive(Clone, Copy)]
struct Candidate {
    id: &'static str,
    label: &'static str,
    protocol: &'static str,
    transport: Option<&'static str>,
}

const CANDIDATES: &[Candidate] = &[
    Candidate {
        id: "masque-h3",
        label: "MASQUE over HTTP/3 (QUIC)",
        protocol: "masque",
        transport: Some("h3"),
    },
    Candidate {
        id: "masque-h2",
        label: "MASQUE over HTTP/2 (TCP)",
        protocol: "masque",
        transport: Some("h2"),
    },
    Candidate {
        id: "wg",
        label: "WireGuard (WARP)",
        protocol: "wg",
        transport: None,
    },
    Candidate {
        id: "gool",
        label: "gool (MASQUE carrying WireGuard)",
        protocol: "gool",
        transport: Some("h3"),
    },
    Candidate {
        id: "gool-classic",
        label: "gool classic (WireGuard in WireGuard)",
        protocol: "gool-classic",
        transport: None,
    },
    Candidate {
        id: "mim",
        label: "MASQUE in MASQUE",
        protocol: "mim",
        transport: Some("h3"),
    },
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub id: String,
    pub index: usize,
    pub total: usize,
    pub label: String,
    pub protocol: String,
    pub transport: Option<String>,
    /// `pending`, `running`, `ok`, `failed`, `cancelled` or `skipped`.
    pub state: String,
    pub detail: String,
    pub elapsed_ms: u64,
    pub command: Option<String>,
    pub loc: Option<String>,
    pub colo: Option<String>,
    pub ip: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoCheckResult {
    pub cancelled: bool,
    pub results: Vec<CheckResult>,
    pub working_commands: Vec<String>,
    pub summary: String,
    pub elapsed_ms: u64,
}

pub fn is_active() -> bool {
    imp::is_active()
}

pub fn cancel() {
    imp::cancel();
}

pub async fn run(
    app: AppHandle,
    settings: Settings,
    binary_path: Option<String>,
) -> Result<AutoCheckResult, String> {
    imp::run(app, settings, binary_path).await
}

fn protocol_flag(protocol: &str) -> &'static str {
    match protocol {
        "wg" => "--wg",
        "gool" => "--gool",
        "gool-classic" => "--gool-classic",
        "mim" => "--mim",
        _ => "--masque",
    }
}

fn candidate_settings(base: &Settings, candidate: &Candidate) -> Settings {
    let mut settings = base.clone();
    settings.insert("protocol".into(), candidate.protocol.into());
    match candidate.transport {
        Some(transport) => {
            settings.insert("transport".into(), transport.into());
        }
        None => {
            settings.remove("transport");
        }
    }
    // The check tests the carrier itself: registration is not an action here, and Tor,
    // Psiphon and an upstream proxy must not hide which connection method worked.
    settings.insert("register".into(), "none".into());
    settings.insert("tor".into(), "off".into());
    settings.insert("psiphon".into(), "off".into());
    settings.insert("upstream".into(), String::new());
    settings
}

fn truthy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

fn shell_arg(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-._/:,=+@%".contains(ch))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// Whether a field's flags make sense for this candidate. Tor and Psiphon are forced off
/// for the check, and protocol-specific peer fields are only useful to their own carrier.
fn applies(field: &Field, protocol: &str) -> bool {
    match field.group {
        "tor" | "psiphon" => false,
        // These three have one flag each that sets both the MASQUE and WireGuard variables,
        // so they belong to every carrier even though the registry files them under MASQUE.
        "masque" => match field.id {
            "no_data_check" | "validate_secs" | "reconnect_secs" => true,
            _ => !matches!(protocol, "wg" | "gool-classic"),
        },
        "protocol" => match field.id {
            "protocol" | "transport" => false,
            "peer" => matches!(protocol, "masque" | "gool" | "mim"),
            "wg_peer" => protocol == "wg",
            "nat64" | "gool_peer" => protocol == "gool",
            "wiw_outer" | "wiw_inner" | "wiw_peers" | "wiw_scan" => protocol == "gool-classic",
            "mim_outer" | "mim_inner" | "mim_peers" | "mim_scan" => protocol == "mim",
            _ => true,
        },
        "identity" => field.id != "register",
        _ => true,
    }
}

/// Builds a copyable `aether ...` line for one candidate from the user's settings. Secrets
/// are never printed, and only values that differ from the registry default are named.
fn report_command(settings: &Settings, protocol: &str, transport: Option<&str>) -> String {
    let mut args: Vec<String> = vec!["aether".to_string(), protocol_flag(protocol).to_string()];
    if let Some(transport) = transport {
        args.push(if transport == "h2" { "--h2" } else { "--h3" }.to_string());
    }

    for field in fields::FIELDS {
        if !applies(field, protocol)
            || field.flag.is_empty()
            || field.envs.is_empty()
            || matches!(field.kind, Kind::Secret)
        {
            continue;
        }
        let raw = fields::value(settings, field.id);
        let effective = if raw.is_empty() { field.default } else { raw };

        match field.kind {
            Kind::Toggle => {
                if truthy(effective) && !truthy(field.default) {
                    args.push(field.flag.to_string());
                }
            }
            Kind::Select => {
                if effective.is_empty() || effective == field.default {
                    continue;
                }
                if field.id == "quick_reconnect" {
                    match effective {
                        "off" => args.push("--no-quick-reconnect".to_string()),
                        "on" => args.push("--quick-reconnect".to_string()),
                        _ => {}
                    }
                    continue;
                }
                if field.id == "ip" {
                    match effective {
                        "v6" => args.push("-6".to_string()),
                        "both" => args.push("--dual".to_string()),
                        other => {
                            args.push(field.flag.to_string());
                            args.push(shell_arg(other));
                        }
                    }
                    continue;
                }
                args.push(field.flag.to_string());
                args.push(shell_arg(effective));
            }
            Kind::Number | Kind::Text | Kind::Secret => {
                if raw.is_empty() || raw == field.default {
                    continue;
                }
                args.push(field.flag.to_string());
                args.push(shell_arg(raw));
            }
        }
    }

    args.join(" ")
}

mod imp {
    use std::collections::HashSet;
    use std::ffi::OsString;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use futures_util::stream::{FuturesUnordered, StreamExt};
    use tokio::io::AsyncReadExt;
    use tokio::process::{Child, ChildStderr, Command};

    use super::*;

    static ACTIVE: AtomicBool = AtomicBool::new(false);
    static CANCEL: AtomicBool = AtomicBool::new(false);
    static RUNS: AtomicU64 = AtomicU64::new(0);

    struct Reset;

    impl Drop for Reset {
        fn drop(&mut self) {
            CANCEL.store(false, Ordering::SeqCst);
            ACTIVE.store(false, Ordering::SeqCst);
        }
    }

    pub(super) fn is_active() -> bool {
        ACTIVE.load(Ordering::SeqCst)
    }

    pub(super) fn cancel() {
        if ACTIVE.load(Ordering::SeqCst) {
            CANCEL.store(true, Ordering::SeqCst);
        }
    }

    fn emit(app: &AppHandle, item: &CheckResult) {
        let _ = app.emit("auto-check", item);
    }

    async fn cancelled() {
        loop {
            if CANCEL.load(Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    struct Plan {
        candidate: Candidate,
        index: usize,
        total: usize,
        settings: Settings,
        command: String,
        socks: SocketAddr,
        config_dir: PathBuf,
    }

    struct Scratch {
        path: PathBuf,
    }

    impl Scratch {
        fn new(data: &Path) -> Result<Self, String> {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis())
                .unwrap_or(0);
            let serial = RUNS.fetch_add(1, Ordering::SeqCst);
            let path = data.join(format!(
                "auto-check-{}-{}-{serial}",
                std::process::id(),
                stamp
            ));
            std::fs::create_dir_all(&path)
                .map_err(|error| format!("Could not create {}: {error}", path.display()))?;
            Ok(Self { path })
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn engine_binary(app: &AppHandle, binary_path: Option<&str>) -> Result<PathBuf, String> {
        #[cfg(target_os = "android")]
        {
            let _ = (app, binary_path);
            let dir = crate::android::native_lib_dir()
                .ok_or_else(|| "Could not find the app's native library folder.".to_string())?;
            let path = PathBuf::from(dir).join("libaether_engine.so");
            if !path.is_file() {
                return Err(format!(
                    "The auto check engine helper is missing from this build ({}).",
                    path.display()
                ));
            }
            Ok(path)
        }
        #[cfg(not(target_os = "android"))]
        {
            crate::binary::resolve(app, binary_path)
                .map(|resolved| resolved.path)
                .ok_or_else(|| {
                    "The engine is not installed. Open the Engine view and download it, or point \
                     Aether - Client at a binary you built, then run the check."
                        .to_string()
                })
        }
    }

    fn native_lib_dir() -> Result<Option<String>, String> {
        #[cfg(target_os = "android")]
        {
            crate::android::native_lib_dir()
                .map(Some)
                .ok_or_else(|| "Could not find the app's native library folder.".to_string())
        }
        #[cfg(not(target_os = "android"))]
        {
            Ok(None)
        }
    }

    /// Reserves one free loopback port per candidate. Every listener stays open until the
    /// set is collected, so the OS cannot hand the same port out twice.
    fn unique_ports(count: usize) -> Result<Vec<u16>, String> {
        let mut listeners = Vec::with_capacity(count);
        let mut ports = Vec::with_capacity(count);
        let mut seen = HashSet::new();
        for _ in 0..count {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .map_err(|error| format!("Could not reserve a local test port: {error}"))?;
            let port = listener
                .local_addr()
                .map_err(|error| format!("Could not read a local test port: {error}"))?
                .port();
            if !seen.insert(port) {
                return Err("Could not reserve distinct test ports.".to_string());
            }
            ports.push(port);
            listeners.push(listener);
        }
        drop(listeners);
        Ok(ports)
    }

    /// Copies the saved identity files into the candidate's own folder so concurrent
    /// engines never race on one identity file, including a first run that provisions one.
    fn copy_identity_files(
        data: &Path,
        dest: &Path,
        custom_base: &str,
        custom_wg: &str,
        custom_masque: &str,
    ) -> Result<(), String> {
        std::fs::create_dir_all(dest)
            .map_err(|error| format!("Could not create {}: {error}", dest.display()))?;
        if let Ok(entries) = std::fs::read_dir(data) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if !(name.starts_with("aether") && name.ends_with(".toml")) {
                    continue;
                }
                let _ = std::fs::copy(&path, dest.join(name));
            }
        }
        let copy_custom = |raw: &str, name: &str| {
            let raw = raw.trim();
            if raw.is_empty() {
                return;
            }
            let given = Path::new(raw);
            let candidate = if given.is_absolute() {
                given.to_path_buf()
            } else {
                data.join(given)
            };
            let source = if candidate.is_file() {
                candidate
            } else {
                given.to_path_buf()
            };
            if source.is_file() {
                let _ = std::fs::copy(source, dest.join(name));
            }
        };
        copy_custom(custom_base, "aether.toml");
        copy_custom(custom_wg, "aether.toml");
        copy_custom(custom_masque, "aether-masque.toml");
        Ok(())
    }

    #[cfg(target_os = "android")]
    fn native_lib_path(native_dir: &str) -> OsString {
        let mut path = OsString::from(native_dir);
        if let Some(existing) = std::env::var_os("LD_LIBRARY_PATH") {
            if !existing.is_empty() {
                path.push(":");
                path.push(existing);
            }
        }
        path
    }

    fn child_environment(
        settings: &Settings,
        config_path: &Path,
        native_dir: Option<&str>,
    ) -> Result<Vec<(String, String)>, String> {
        let mut env = fields::env_vars(settings)?;
        env.retain(|(key, _)| {
            !matches!(
                key.as_str(),
                "AETHER_CONFIG"
                    | "AETHER_NATIVE_LIB_DIR"
                    | "AETHER_LOG_LEVEL"
                    | "AETHER_WG_CONFIG"
                    | "AETHER_MASQUE_CONFIG"
            )
        });
        env.push((
            "AETHER_CONFIG".to_string(),
            config_path.to_string_lossy().to_string(),
        ));
        #[cfg(target_os = "android")]
        {
            let native_dir = native_dir
                .ok_or_else(|| "Could not find the app's native library folder.".to_string())?;
            env.push(("AETHER_NATIVE_LIB_DIR".to_string(), native_dir.to_string()));
        }
        #[cfg(not(target_os = "android"))]
        let _ = native_dir;
        env.push(("AETHER_LOG_LEVEL".to_string(), "error".to_string()));
        env.push(("RUST_LOG".to_string(), "error".to_string()));
        Ok(env)
    }

    async fn stop_child(child: &mut Child) {
        if let Some(pid) = child.id() {
            #[cfg(unix)]
            unsafe {
                // The candidate and anything it started share this process group, so no
                // transport or helper outlives a finished or cancelled check.
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            #[cfg(windows)]
            {
                // Windows has no process group signal; taskkill takes the whole tree.
                let mut command = std::process::Command::new("taskkill");
                command
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let _ = crate::no_console(&mut command).status();
            }
            #[cfg(not(any(unix, windows)))]
            let _ = pid;
        }
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    }

    async fn last_stderr(stderr: Option<ChildStderr>) -> String {
        let Some(mut stderr) = stderr else {
            return String::new();
        };
        let mut text = String::new();
        let _ = tokio::time::timeout(Duration::from_millis(500), stderr.read_to_string(&mut text))
            .await;
        text.lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("")
            .to_string()
    }

    fn base_result(
        candidate: &Candidate,
        index: usize,
        total: usize,
        command: &str,
    ) -> CheckResult {
        CheckResult {
            id: candidate.id.to_string(),
            index,
            total,
            label: candidate.label.to_string(),
            protocol: candidate.protocol.to_string(),
            transport: candidate.transport.map(str::to_string),
            state: "pending".to_string(),
            detail: "Waiting.".to_string(),
            elapsed_ms: 0,
            command: Some(command.to_string()),
            loc: None,
            colo: None,
            ip: None,
        }
    }

    fn finish(
        mut item: CheckResult,
        state: &str,
        detail: String,
        started: Instant,
        probe: Option<crate::ProxyTest>,
    ) -> CheckResult {
        item.state = state.to_string();
        item.detail = detail;
        item.elapsed_ms = started.elapsed().as_millis() as u64;
        if let Some(probe) = probe {
            item.loc = probe.loc;
            item.colo = probe.colo;
            item.ip = probe.ip;
        }
        item
    }

    async fn test_candidate(
        binary: &Path,
        data: &Path,
        native_dir: Option<&str>,
        plan: Plan,
    ) -> CheckResult {
        let started = Instant::now();
        let item = base_result(&plan.candidate, plan.index, plan.total, &plan.command);

        let config_path = plan.config_dir.join("aether.toml");
        let custom_base = fields::value(&plan.settings, "config").to_string();
        let custom_wg = fields::value(&plan.settings, "wg_config").to_string();
        let custom_masque = fields::value(&plan.settings, "masque_config").to_string();
        if let Err(error) = copy_identity_files(
            data,
            &plan.config_dir,
            &custom_base,
            &custom_wg,
            &custom_masque,
        ) {
            return finish(item, "failed", error, started, None);
        }
        let env = match child_environment(&plan.settings, &config_path, native_dir) {
            Ok(env) => env,
            Err(error) => return finish(item, "failed", error, started, None),
        };

        let mut command = Command::new(binary);
        command
            .current_dir(data)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            // A process group lets cancel and timeout take down any helper the engine started.
            command.process_group(0);
        }
        #[cfg(target_os = "android")]
        if let Some(native_dir) = native_dir {
            // The launcher that starts an app process sets this from the classloader; a child
            // process needs it to find libc++_shared.so beside the engine helper.
            command.env("LD_LIBRARY_PATH", native_lib_path(native_dir));
        }
        // A bundled Windows app has no console of its own.
        let _ = crate::no_console(command.as_std_mut());
        // The app process keeps the tunnel's environment between runs; the child must see
        // only the settings built for this candidate.
        let stale: Vec<OsString> = std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| {
                let text = key.to_string_lossy();
                text.starts_with("AETHER_")
                    || text == "RUST_LOG"
                    || matches!(
                        text.to_ascii_lowercase().as_str(),
                        "http_proxy" | "https_proxy" | "all_proxy" | "no_proxy"
                    )
            })
            .collect();
        for key in stale {
            command.env_remove(key);
        }
        command.envs(
            env.iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        );

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return finish(
                    item,
                    "failed",
                    format!("Could not start the engine helper: {error}"),
                    started,
                    None,
                )
            }
        };
        let mut stderr = child.stderr.take();

        let deadline = started + STARTUP_WAIT;
        let mut last_probe: Option<crate::ProxyTest> = None;
        let mut last_error: Option<String> = None;

        loop {
            if CANCEL.load(Ordering::SeqCst) {
                stop_child(&mut child).await;
                return finish(
                    item,
                    "cancelled",
                    "Stopped before this method finished.".into(),
                    started,
                    None,
                );
            }

            match child.try_wait() {
                Ok(Some(status)) => {
                    let error = last_stderr(stderr.take()).await;
                    stop_child(&mut child).await;
                    let detail = if error.is_empty() {
                        format!("The engine exited before a route was ready ({status}).")
                    } else {
                        format!("The engine exited: {error}")
                    };
                    return finish(item, "failed", detail, started, last_probe);
                }
                Ok(None) => {}
                Err(error) => {
                    stop_child(&mut child).await;
                    return finish(
                        item,
                        "failed",
                        format!("Could not check the engine helper: {error}"),
                        started,
                        last_probe,
                    );
                }
            }

            if crate::tunnel::socks_answers(plan.socks) {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let outcome = tokio::select! {
                    result = tokio::time::timeout(remaining, crate::probe_proxy(plan.socks)) => result,
                    _ = cancelled() => {
                        stop_child(&mut child).await;
                        return finish(
                            item,
                            "cancelled",
                            "Stopped while the request was in flight.".into(),
                            started,
                            None,
                        );
                    }
                };
                match outcome {
                    Ok(Ok(probe)) if probe.ok => {
                        stop_child(&mut child).await;
                        return finish(item, "ok", probe.detail.clone(), started, Some(probe));
                    }
                    Ok(Ok(probe)) => {
                        last_error = Some(probe.detail.clone());
                        last_probe = Some(probe);
                    }
                    Ok(Err(error)) => {
                        last_error = Some(error);
                        last_probe = None;
                    }
                    Err(_) => {
                        last_error = Some(format!(
                            "Timed out after {} s waiting for a route.",
                            STARTUP_WAIT.as_secs()
                        ));
                    }
                }
            }

            let now = Instant::now();
            if now >= deadline {
                stop_child(&mut child).await;
                let detail = match (&last_probe, &last_error) {
                    (Some(probe), _) => format!(
                        "No working route after {} s: {}",
                        STARTUP_WAIT.as_secs(),
                        probe.detail
                    ),
                    (None, Some(error)) => format!(
                        "No working route after {} s: {error}",
                        STARTUP_WAIT.as_secs()
                    ),
                    (None, None) => format!(
                        "Timed out after {} s waiting for a route.",
                        STARTUP_WAIT.as_secs()
                    ),
                };
                return finish(item, "failed", detail, started, last_probe);
            }

            let wait = deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(300));
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = cancelled() => {
                    stop_child(&mut child).await;
                    return finish(
                        item,
                        "cancelled",
                        "Stopped before this method finished.".into(),
                        started,
                        None,
                    );
                }
            }
        }
    }

    async fn check_inner(
        app: &AppHandle,
        settings: &Settings,
        binary_path: Option<&str>,
        started: Instant,
    ) -> Result<AutoCheckResult, String> {
        let total = CANDIDATES.len();
        let binary = engine_binary(app, binary_path)?;
        let data = crate::binary::data_dir(app)?;
        let native_dir = native_lib_dir()?;
        let ports = unique_ports(total)?;
        let scratch = Scratch::new(&data)?;

        let mut plans: Vec<Plan> = Vec::with_capacity(total);
        let mut commands: Vec<String> = Vec::with_capacity(total);
        for (index, candidate) in CANDIDATES.iter().enumerate() {
            let candidate = *candidate;
            let mut config = candidate_settings(settings, &candidate);
            let command = report_command(&config, candidate.protocol, candidate.transport);
            // Each child gets its own loopback port and never an HTTP proxy, so the six
            // engines can start together without colliding on a listener. The copyable
            // command above still uses the user's own bind address.
            let socks = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), ports[index]);
            config.insert("bind".into(), socks.to_string());
            config.remove("http_proxy");
            config.remove("wg_config");
            config.remove("masque_config");
            let mut item = base_result(&candidate, index, total, &command);
            item.state = "running".into();
            item.detail = "Starting the engine and looking for a route…".into();
            emit(app, &item);
            commands.push(command.clone());
            plans.push(Plan {
                candidate,
                index,
                total,
                settings: config,
                command,
                socks,
                config_dir: scratch.path.join(candidate.id),
            });
        }

        let mut running = FuturesUnordered::new();
        for plan in plans {
            let binary = binary.clone();
            let data = data.clone();
            let native_dir = native_dir.clone();
            running.push(async move {
                test_candidate(&binary, &data, native_dir.as_deref(), plan).await
            });
        }

        let mut results: Vec<Option<CheckResult>> = (0..total).map(|_| None).collect();
        let mut was_cancelled = CANCEL.load(Ordering::SeqCst);
        while let Some(item) = running.next().await {
            if item.state == "cancelled" {
                was_cancelled = true;
            }
            emit(app, &item);
            if let Some(slot) = results.get_mut(item.index) {
                *slot = Some(item);
            }
        }
        let results: Vec<CheckResult> = results
            .into_iter()
            .enumerate()
            .map(|(index, slot)| {
                slot.unwrap_or_else(|| {
                    let candidate = CANDIDATES[index];
                    let mut missing = base_result(&candidate, index, total, &commands[index]);
                    missing.state = "cancelled".into();
                    missing.detail = "Stopped before this method finished.".into();
                    missing
                })
            })
            .collect();

        let working: Vec<String> = results
            .iter()
            .filter(|item| item.state == "ok")
            .filter_map(|item| item.command.clone())
            .collect();
        let passed = working.len();
        let completed = results
            .iter()
            .filter(|item| matches!(item.state.as_str(), "ok" | "failed"))
            .count();
        let summary = if was_cancelled {
            format!("Check stopped after {completed} of {total} methods; {passed} worked.")
        } else if passed == 0 {
            "No method carried a real request. Check the activity log and try again.".to_string()
        } else if passed == total {
            format!(
                "All {total} methods carried a real request. Use one of the working commands below."
            )
        } else {
            format!(
                "{passed} of {total} methods carried a real request. Use one of the working commands below."
            )
        };

        Ok(AutoCheckResult {
            cancelled: was_cancelled,
            results,
            working_commands: working,
            summary,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }

    fn tunnel_active(app: &AppHandle) -> bool {
        #[cfg(target_os = "android")]
        {
            let _ = app;
            crate::android::is_running()
        }
        #[cfg(not(target_os = "android"))]
        {
            crate::tunnel::is_running(app)
                || crate::tun::status(app).active
                || crate::tun::is_busy()
        }
    }

    pub(super) async fn run(
        app: AppHandle,
        settings: Settings,
        binary_path: Option<String>,
    ) -> Result<AutoCheckResult, String> {
        {
            // The tunnel, a system-route change and this check are exclusive. The gate makes
            // the "is the other side active?" test and the claim one step, so neither can
            // slip past the other while both are starting.
            let _gate = crate::START_GATE
                .lock()
                .map_err(|_| "Internal state error.".to_string())?;
            if tunnel_active(&app) {
                return Err("Stop the tunnel before running the automatic network check.".into());
            }
            if ACTIVE
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Err("A network check is already running.".into());
            }
            // Re-check after claiming: an operation already in progress may have finished
            // before the gate was handed over.
            if tunnel_active(&app) {
                ACTIVE.store(false, Ordering::SeqCst);
                return Err("Stop the tunnel before running the automatic network check.".into());
            }
        }
        let _reset = Reset;
        CANCEL.store(false, Ordering::SeqCst);

        let started = Instant::now();
        check_inner(&app, &settings, binary_path.as_deref(), started).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(pairs: &[(&str, &str)]) -> Settings {
        let mut settings = fields::defaults();
        for (key, value) in pairs {
            settings.insert((*key).to_string(), (*value).to_string());
        }
        settings
    }

    fn candidate(id: &str) -> Candidate {
        *CANDIDATES
            .iter()
            .find(|item| item.id == id)
            .expect("candidate")
    }

    #[test]
    fn every_advertised_method_has_a_candidate() {
        let ids: Vec<&str> = CANDIDATES.iter().map(|item| item.id).collect();
        assert_eq!(
            ids,
            [
                "masque-h3",
                "masque-h2",
                "wg",
                "gool",
                "gool-classic",
                "mim"
            ]
        );
        assert_eq!(
            CANDIDATES
                .iter()
                .filter(|item| item.protocol == "masque")
                .count(),
            2
        );
    }

    #[test]
    fn defaults_report_the_plain_protocol_flags() {
        let settings = fields::defaults();
        let masque = candidate("masque-h3");
        let config = candidate_settings(&settings, &masque);
        assert_eq!(
            report_command(&config, masque.protocol, masque.transport),
            "aether --masque --h3"
        );

        let h2 = candidate("masque-h2");
        let config = candidate_settings(&settings, &h2);
        assert_eq!(
            report_command(&config, h2.protocol, h2.transport),
            "aether --masque --h2"
        );

        let wg = candidate("wg");
        let config = candidate_settings(&settings, &wg);
        assert_eq!(
            report_command(&config, wg.protocol, wg.transport),
            "aether --wg"
        );
    }

    #[test]
    fn the_check_does_not_let_tor_psiphon_or_registration_hide_the_carrier() {
        let base = with(&[
            ("tor", "inside"),
            ("psiphon", "reverse"),
            ("upstream", "socks5://127.0.0.1:1080"),
            ("register", "all"),
        ]);
        let wg = candidate("wg");
        let config = candidate_settings(&base, &wg);
        assert_eq!(config.get("tor").map(String::as_str), Some("off"));
        assert_eq!(config.get("psiphon").map(String::as_str), Some("off"));
        assert_eq!(config.get("upstream").map(String::as_str), Some(""));
        assert_eq!(config.get("register").map(String::as_str), Some("none"));
        assert_eq!(config.get("protocol").map(String::as_str), Some("wg"));
    }

    #[test]
    fn user_settings_are_carried_into_a_shell_safe_command() {
        let base = with(&[
            ("bind", "127.0.0.1:1900"),
            ("scan", "turbo"),
            ("quick_reconnect", "off"),
            ("exit_loc", "!IR,RU"),
            ("ip", "v6"),
            ("tor", "inside"),
            ("gool_peer", "162.159.192.1:2408"),
            ("access_secret", "shh-never-print"),
        ]);
        let masque = candidate("masque-h3");
        let config = candidate_settings(&base, &masque);
        let line = report_command(&config, masque.protocol, masque.transport);

        assert!(line.starts_with("aether --masque --h3 "));
        assert!(line.contains("--bind 127.0.0.1:1900"));
        assert!(line.contains("--scan turbo"));
        assert!(line.contains("--no-quick-reconnect"));
        assert!(line.contains("--exit-loc '!IR,RU'"));
        assert!(line.contains("-6"));
        assert!(!line.contains("--tor"));
        assert!(!line.contains("--gool-peer"));
        assert!(!line.contains("shh-never-print"));
        assert!(!line.contains("--access-secret"));

        let gool = candidate("gool");
        let config = candidate_settings(&base, &gool);
        let line = report_command(&config, gool.protocol, gool.transport);
        assert!(line.starts_with("aether --gool --h3 "));
        assert!(line.contains("--gool-peer 162.159.192.1:2408"));
    }

    #[test]
    fn classic_gool_has_no_masque_transport_flag() {
        let base = with(&[("wiw_peers", "198.51.100.1:2408,198.51.100.2:2408")]);
        let classic = candidate("gool-classic");
        let config = candidate_settings(&base, &classic);
        assert_eq!(config.get("transport"), None);
        let line = report_command(&config, classic.protocol, classic.transport);
        assert!(line.starts_with("aether --gool-classic "));
        assert!(line.contains("--wiw-peers 198.51.100.1:2408,198.51.100.2:2408"));
        assert!(!line.contains("--h3"));
        assert!(!line.contains("--h2"));
    }

    #[test]
    fn toggles_and_selects_use_the_cli_flags_not_their_environment_values() {
        let base = with(&[
            ("no_quic_v2", "1"),
            ("opener", "stun"),
            ("scan", "thorough"),
            ("noize", "gfw"),
            ("tls_cert_compression", "zlib"),
            ("tls_alps", "old"),
            ("ip", "both"),
            ("no_data_check", "1"),
            ("validate_secs", "7"),
            ("reconnect_secs", "9"),
            ("quick_reconnect", "auto"),
            ("stats", "0"),
        ]);
        let masque = candidate("masque-h3");
        let config = candidate_settings(&base, &masque);
        let line = report_command(&config, masque.protocol, masque.transport);

        assert!(line.contains("--no-quic-v2"));
        assert!(line.contains("--opener stun"));
        assert!(line.contains("--scan thorough"));
        assert!(line.contains("--noize gfw"));
        assert!(line.contains("--tls-cert-compression zlib"));
        assert!(line.contains("--tls-alps old"));
        assert!(line.contains("--dual"));
        assert!(line.contains("--no-data-check"));
        assert!(line.contains("--validate-secs 7"));
        assert!(line.contains("--reconnect-secs 9"));
        assert!(!line.contains("quick-reconnect"));
        assert!(!line.contains("--stats"));
        assert!(!line.contains("AETHER_"));

        let wg = candidate("wg");
        let config = candidate_settings(&base, &wg);
        let line = report_command(&config, wg.protocol, wg.transport);
        assert!(line.starts_with("aether --wg "));
        assert!(line.contains("--no-data-check"));
        assert!(line.contains("--validate-secs 7"));
        assert!(line.contains("--reconnect-secs 9"));
        assert!(!line.contains("--opener"));
        assert!(line.contains("--noize gfw"));
    }

    #[test]
    fn every_candidate_gets_its_own_protocol_flag_and_only_its_peer_fields() {
        let base = with(&[
            ("peer", "162.159.192.1:2408"),
            ("wg_peer", "162.159.192.2:2408"),
            ("nat64", "NL"),
            ("gool_peer", "162.159.192.3:2408"),
            ("wiw_outer", "198.51.100.1:2408"),
            ("mim_outer", "198.51.100.2:2408"),
        ]);
        let expected = [
            ("masque-h3", "aether --masque --h3"),
            ("masque-h2", "aether --masque --h2"),
            ("wg", "aether --wg"),
            ("gool", "aether --gool --h3"),
            ("gool-classic", "aether --gool-classic"),
            ("mim", "aether --mim --h3"),
        ];
        for (id, prefix) in expected {
            let candidate = candidate(id);
            let config = candidate_settings(&base, &candidate);
            let line = report_command(&config, candidate.protocol, candidate.transport);
            assert!(line.starts_with(prefix), "{id}: {line}");
            assert_eq!(
                line.contains("--peer "),
                matches!(id, "masque-h3" | "masque-h2" | "gool" | "mim"),
                "{id}: {line}"
            );
            assert_eq!(line.contains("--wg-peer "), id == "wg", "{id}: {line}");
            assert_eq!(line.contains("--nat64 "), id == "gool", "{id}: {line}");
            assert_eq!(line.contains("--gool-peer "), id == "gool", "{id}: {line}");
            assert_eq!(
                line.contains("--wiw-outer "),
                id == "gool-classic",
                "{id}: {line}"
            );
            assert_eq!(line.contains("--mim-outer "), id == "mim", "{id}: {line}");
        }
    }
}
