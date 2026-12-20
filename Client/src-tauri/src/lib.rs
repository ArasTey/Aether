#![allow(clippy::needless_return)]

mod apps;
mod auto_check;
mod binary;
#[cfg(not(target_os = "android"))]
mod clipboard;
mod command;
mod diagnostics;
mod fields;
#[cfg(not(target_os = "android"))]
mod tray;
mod tun;
mod tunnel;

#[cfg(target_os = "android")]
mod android;

use std::net::SocketAddr;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use fields::Settings;

/// Serializes "is a tunnel starting?" against "is an auto check starting?" so the two
/// exclusive operations cannot both pass their guard at the same moment.
pub(crate) static START_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Schema {
    groups: &'static [fields::Group],
    fields: &'static [fields::Field],
}

pub fn field_groups() -> &'static [fields::Group] {
    fields::GROUPS
}

pub fn field_list() -> &'static [fields::Field] {
    fields::FIELDS
}

/// The environment a first run would build, for the command-line helper and tests.
pub fn field_env(overrides: &Settings) -> Result<Vec<(String, String)>, String> {
    let mut settings = fields::defaults();
    settings.extend(overrides.clone());
    fields::env_vars(&settings)
}

#[tauri::command]
fn field_schema() -> Schema {
    Schema {
        groups: fields::GROUPS,
        fields: fields::FIELDS,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppPaths {
    data_dir: String,
    bin_dir: String,
    platform: String,
    arch: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    program: String,
    env: Vec<String>,
    cwd: String,
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProxyTest {
    pub(crate) ok: bool,
    pub(crate) warp: Option<String>,
    pub(crate) loc: Option<String>,
    pub(crate) ip: Option<String>,
    pub(crate) colo: Option<String>,
    pub(crate) elapsed_ms: u128,
    pub(crate) detail: String,
    pub(crate) raw: String,
}

/// Android's per-app split-tunnel choice, passed with Start.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnRouting {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub packages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    pub package: String,
    pub label: String,
}

#[tauri::command]
fn start_tunnel(
    app: AppHandle,
    settings: Settings,
    binary_path: Option<String>,
    routing: Option<VpnRouting>,
) -> Result<(), String> {
    if tun::status(&app).active {
        return Err(
            "System traffic is routed through the current tunnel. Turn that off before you \
             start another tunnel."
                .into(),
        );
    }
    #[cfg(target_os = "android")]
    {
        let _ = binary_path;
        android::start(&app, &settings, routing.unwrap_or_default())
    }
    #[cfg(not(target_os = "android"))]
    {
        // Refuse a malformed edited-storage value before the engine is spawned, even though
        // the per-app choice is applied when system routing starts.
        let choice = routing.unwrap_or_default();
        apps::normalize_routing(&choice)?;
        tunnel::start(&app, &settings, binary_path.as_deref(), Some(&choice))
    }
}

#[tauri::command]
fn stop_tunnel(app: AppHandle) -> Result<(), String> {
    tunnel::stop(&app)
}

#[tauri::command]
fn tunnel_status(app: AppHandle) -> tunnel::Status {
    tunnel::status(&app)
}

#[tauri::command]
fn tun_status(app: AppHandle) -> tun::TunStatus {
    tun::status(&app)
}

/// Turns a pasted `aether ...` line into the same settings the form edits. It changes
/// nothing on disk and does not start the tunnel; the interface applies the result.
#[tauri::command]
fn apply_command(line: String) -> Result<command::Applied, String> {
    command::apply(&line)
}

/// Copies text to the system clipboard. The web clipboard is gesture-gated and is refused
/// inside the Android shell, so the platform clipboard is the reliable path; the web APIs
/// remain only as a fallback.
#[cfg(target_os = "android")]
#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    android::copy_to_clipboard(&text)
}

// Clipboard helpers can wait on another process, so keep that work off the interface thread.
#[cfg(not(target_os = "android"))]
#[tauri::command]
async fn copy_text(text: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || clipboard::copy(&text))
        .await
        .map_err(|error| format!("The clipboard task failed: {error}"))?
}

/// A bundled build has no console of its own, so every console helper it spawns would open a
/// window over the interface and join a console session it does not belong to. Ask Windows for
/// no console at all; elsewhere there is nothing to hide.
#[cfg(windows)]
fn no_console(command: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
fn no_console(command: &mut Command) -> &mut Command {
    command
}

/// The Quick Settings tile's request, once. Android keeps it until the interface is ready;
/// the desktop tray menu queues connect through the same path on every desktop platform.
#[tauri::command]
fn take_quick_action() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        crate::android::take_quick_action()
    }
    #[cfg(not(target_os = "android"))]
    {
        crate::tray::take_quick_action()
    }
}

#[tauri::command]
async fn start_system_route(
    app: AppHandle,
    settings: Settings,
    binary_path: Option<String>,
    routing: Option<VpnRouting>,
) -> Result<tun::TunStatus, String> {
    // Android routes through the VpnService, not a sing-box default route.
    if cfg!(target_os = "android") {
        let _ = (app, settings, binary_path, routing);
        return Err("System traffic is already carried by the VPN on this platform.".into());
    }
    tun::start(&app, &settings, binary_path.as_deref(), routing.as_ref()).await
}

#[tauri::command]
async fn stop_system_route(app: AppHandle) -> Result<tun::TunStatus, String> {
    if cfg!(target_os = "android") {
        let _ = app;
        return Err("System traffic is already carried by the VPN on this platform.".into());
    }
    tauri::async_runtime::spawn_blocking(move || tun::stop(&app))
        .await
        .map_err(|error| format!("The routing task failed: {error}"))?
}

#[tauri::command]
fn binary_status(app: AppHandle, binary_path: Option<String>) -> binary::BinaryInfo {
    binary::info(&app, binary_path.as_deref())
}

#[tauri::command]
async fn download_binary(app: AppHandle) -> Result<binary::BinaryInfo, String> {
    binary::download(&app).await
}

#[tauri::command]
async fn release_info() -> Result<binary::ReleaseInfo, String> {
    binary::release_info().await
}

#[tauri::command]
fn app_paths(app: AppHandle) -> Result<AppPaths, String> {
    Ok(AppPaths {
        data_dir: binary::data_dir(&app)?.display().to_string(),
        bin_dir: binary::bin_dir(&app)?.display().to_string(),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    })
}

#[tauri::command]
fn open_data_dir(app: AppHandle) -> Result<String, String> {
    let dir = binary::data_dir(&app)?;
    open_path(&dir)?;
    Ok(dir.display().to_string())
}

#[tauri::command]
fn open_project() -> Result<(), String> {
    open_url("https://github.com/CluvexStudio/Aether")
}

#[tauri::command]
fn preview_command(app: AppHandle, settings: Settings, binary_path: Option<String>) -> Preview {
    let program = binary::resolve(&app, binary_path.as_deref())
        .map(|resolved| resolved.path.display().to_string())
        .unwrap_or_else(|| "aether".to_string());
    let cwd = binary::data_dir(&app)
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| String::new());

    match fields::env_vars(&settings) {
        Ok(vars) => Preview {
            program,
            env: vars
                .into_iter()
                .map(|(key, value)| {
                    let secret = fields::FIELDS.iter().any(|field| {
                        field.kind == fields::Kind::Secret && field.envs.contains(&key.as_str())
                    });
                    if secret {
                        format!("{key}=••••••")
                    } else {
                        format!("{key}={value}")
                    }
                })
                .collect(),
            cwd,
            error: None,
        },
        Err(error) => Preview {
            program,
            env: Vec::new(),
            cwd,
            error: Some(error),
        },
    }
}

#[tauri::command]
async fn register_identities(
    app: AppHandle,
    settings: Settings,
    binary_path: Option<String>,
    which: String,
) -> Result<String, String> {
    if tunnel::is_running(&app) {
        return Err("Stop the tunnel before registering identities.".into());
    }
    match which.as_str() {
        "masque" | "wg" | "gool" | "gool-classic" | "mim" | "all" => {}
        other => return Err(format!("Unknown identity set '{other}'.")),
    }

    let resolved = binary::resolve(&app, binary_path.as_deref()).ok_or_else(|| {
        "The engine is not installed. Download it on the Setup view first.".to_string()
    })?;
    let mut settings = settings;
    settings.insert("register".into(), which);
    let env = fields::env_vars(&settings)?;
    let cwd = binary::data_dir(&app)?;

    let output = tauri::async_runtime::spawn_blocking(move || {
        let mut command = Command::new(&resolved.path);
        command.current_dir(&cwd).stdin(Stdio::null());
        for (key, _) in std::env::vars_os() {
            let key_text = key.to_string_lossy();
            if key_text.starts_with("AETHER_") || key_text == "RUST_LOG" {
                command.env_remove(&key);
            }
        }
        for (key, value) in env {
            command.env(key, value);
        }
        let result = command
            .output()
            .map_err(|error| format!("Could not run Aether: {error}"))?;
        let mut text = String::from_utf8_lossy(&result.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&result.stderr));
        if result.status.success() {
            Ok(text)
        } else {
            Err(format!("Registration failed.\n{text}"))
        }
    })
    .await
    .map_err(|error| format!("The registration task failed: {error}"))??;

    for line in output.lines() {
        let _ = app.emit(
            "tunnel-log",
            serde_json::json!({
                "stream": "stdout",
                "line": line,
                "ts": now_ms(),
            }),
        );
    }

    Ok(output)
}

#[cfg(target_os = "android")]
#[tauri::command]
fn installed_apps() -> Result<Vec<InstalledApp>, String> {
    android::installed_apps()
}

// Listing installed apps can start a helper (Start Menu or bundle lookup), so keep it
// off the interface thread.
#[cfg(not(target_os = "android"))]
#[tauri::command]
async fn installed_apps() -> Result<Vec<InstalledApp>, String> {
    tauri::async_runtime::spawn_blocking(apps::list_installed)
        .await
        .map_err(|error| format!("The installed app task failed: {error}"))?
}

#[tauri::command]
async fn auto_check_methods(
    app: AppHandle,
    settings: Settings,
    binary_path: Option<String>,
) -> Result<auto_check::AutoCheckResult, String> {
    auto_check::run(app, settings, binary_path).await
}

#[tauri::command]
fn cancel_auto_check() {
    auto_check::cancel();
}

#[tauri::command]
async fn test_proxy(socks: String) -> Result<ProxyTest, String> {
    let addr: SocketAddr = socks
        .trim()
        .parse()
        .map_err(|_| "The proxy address must look like 127.0.0.1:1819.".to_string())?;
    let addr = loopback_target(addr);
    probe_proxy(addr).await
}

/// Sends a real HTTPS request through a SOCKS5 listener and reports whether WARP carried
/// it. Shared by the Run screen's Check route and the Android method auto-check.
pub(crate) async fn probe_proxy(addr: SocketAddr) -> Result<ProxyTest, String> {
    let proxy = reqwest::Proxy::all(format!("socks5h://{addr}"))
        .map_err(|error| format!("Could not use {addr} as a proxy: {error}"))?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(Duration::from_secs(25))
        .user_agent(format!(
            "Aether - Client/{} (+https://github.com/CluvexStudio/Aether)",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .map_err(|error| format!("Could not build the test client: {error}"))?;

    let started = Instant::now();
    let response = match client
        .get("https://www.cloudflare.com/cdn-cgi/trace")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            return Ok(ProxyTest {
                ok: false,
                warp: None,
                loc: None,
                ip: None,
                colo: None,
                elapsed_ms: started.elapsed().as_millis(),
                detail: format!("Could not reach Cloudflare through the proxy: {error}"),
                raw: String::new(),
            });
        }
    };

    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(&format!("{name}=")))
            .map(|value| value.trim().to_string())
    };
    let warp = field("warp");
    let loc = field("loc");
    let ip = field("ip");
    let colo = field("colo");

    let ok = status.is_success() && warp.as_deref() == Some("on");
    let detail = if ok {
        "The tunnel carried a real request; WARP is on.".to_string()
    } else if !status.is_success() {
        format!("Cloudflare answered HTTP {status} through the proxy.")
    } else {
        "The request went through, but WARP is not on. The proxy may belong to another tool, or \
         the tunnel is still starting."
            .to_string()
    };

    Ok(ProxyTest {
        ok,
        warp,
        loc,
        ip,
        colo,
        elapsed_ms: started.elapsed().as_millis(),
        detail,
        raw: text,
    })
}

pub(crate) fn loopback_target(addr: SocketAddr) -> SocketAddr {
    if !addr.ip().is_unspecified() {
        return addr;
    }
    match addr {
        SocketAddr::V4(value) => SocketAddr::new(
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            value.port(),
        ),
        SocketAddr::V6(value) => SocketAddr::new(
            std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
            value.port(),
        ),
    }
}

#[cfg(target_os = "macos")]
fn open_path(path: &Path) -> Result<(), String> {
    Command::new("open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open {}: {error}", path.display()))
}

#[cfg(windows)]
fn open_path(path: &Path) -> Result<(), String> {
    Command::new("explorer")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open {}: {error}", path.display()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_path(path: &Path) -> Result<(), String> {
    Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open {}: {error}", path.display()))
}

#[cfg(target_os = "macos")]
fn open_url(url: &str) -> Result<(), String> {
    Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open {url}: {error}"))
}

#[cfg(windows)]
fn open_url(url: &str) -> Result<(), String> {
    Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open {url}: {error}"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_url(url: &str) -> Result<(), String> {
    Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open {url}: {error}"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(tunnel::AppState::default())
        .setup(|app| {
            // A bundled build has no console, so anything that goes wrong in the stop path has
            // to be written down before it can be read.
            diagnostics::install(app);
            // The engine logs to stderr, which an Android app does not have. Route it to
            // the activity log instead, and remember the handle the JNI bridge needs.
            #[cfg(target_os = "android")]
            {
                android::install_logger();
                android::attach(app.handle().clone());
            }
            // The tray mirrors Android's tile and notification on every desktop platform.
            #[cfg(not(target_os = "android"))]
            {
                tray::install(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            field_schema,
            start_tunnel,
            stop_tunnel,
            tunnel_status,
            binary_status,
            tun_status,
            apply_command,
            copy_text,
            take_quick_action,
            start_system_route,
            stop_system_route,
            download_binary,
            release_info,
            app_paths,
            open_data_dir,
            open_project,
            preview_command,
            register_identities,
            test_proxy,
            installed_apps,
            auto_check_methods,
            cancel_auto_check,
        ])
        .build(tauri::generate_context!())
        .expect("error while building the Aether - Client window")
        .run(|app, event| {
            match event {
                // A foreground service keeps this process alive after the activity is gone,
                // so the tunnel outlives the window. Keep the process too; the next launch
                // arrives as `ActivityRequested` and gets a fresh window.
                #[cfg(target_os = "android")]
                tauri::RunEvent::ExitRequested { api, .. } => {
                    if android::is_running() {
                        api.prevent_exit();
                    } else {
                        tunnel::shutdown(app);
                    }
                }
                #[cfg(target_os = "android")]
                tauri::RunEvent::ActivityRequested { activity_id, .. } => {
                    open_window(app, activity_id);
                }
                #[cfg(not(target_os = "android"))]
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit => {
                    tun::stop_quiet(app);
                    tunnel::shutdown(app);
                }
                #[cfg(not(target_os = "android"))]
                tauri::RunEvent::WindowEvent {
                    event: tauri::WindowEvent::CloseRequested { api, .. },
                    ..
                } => {
                    // A live tunnel hides to the tray, like Android's foreground service.
                    if hide_to_tray_on_close(app) {
                        api.prevent_close();
                    } else {
                        tun::stop_quiet(app);
                        tunnel::shutdown(app);
                        app.exit(0);
                    }
                }
                _ => {}
            }
        });
}

/// Every desktop platform carries the tray icon. Closing a live window hides it there so
/// the tunnel and system route keep running until Disconnect or Quit.
#[cfg(not(target_os = "android"))]
fn hide_to_tray_on_close(app: &AppHandle) -> bool {
    tray::keep_running_on_close(app)
}

#[cfg(target_os = "android")]
#[allow(dead_code)]
fn hide_to_tray_on_close(_app: &AppHandle) -> bool {
    false
}

/// Attaches the interface to an activity the system created while this process stayed alive
/// for a running tunnel. Without a window the activity would stay blank.
#[cfg(target_os = "android")]
fn open_window(app: &AppHandle, activity_id: i32) {
    let next =
        tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
            .title("Aether - Client")
            .activity_id(activity_id)
            .build();
    if let Err(error) = next {
        log::error!("[window] the new activity could not be attached: {error}");
    }
}
