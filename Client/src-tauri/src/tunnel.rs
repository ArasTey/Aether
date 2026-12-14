//! Supervises the Aether child process: start, stream logs, publish stats, stop cleanly,
//! and make sure nothing is left behind when the window closes.
//!
//! On Android the engine is linked into the app and the tun is the system VPN, so the
//! child-process half of this module is unused there. `android.rs` owns that platform.
#![cfg_attr(target_os = "android", allow(dead_code, unused_imports))]

use std::io::{BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::binary;
use crate::fields::{self, Settings};

pub struct Runner {
    child: Child,
    pid: u32,
    socks: SocketAddr,
    started: Instant,
    stop_requested: bool,
    stop_at: Option<Instant>,
    connected: bool,
    last_up: String,
    last_down: String,
    up_bytes: u64,
    down_bytes: u64,
    /// When the last counter line arrived, and its totals, so the readout shows a real
    /// bytes-per-second figure over the engine's own reporting interval.
    sampled_at: Instant,
    sampled_up: u64,
    sampled_down: u64,
    up_rate: u64,
    down_rate: u64,
}

pub struct AppState {
    pub runner: Mutex<Option<Runner>>,
    pub status: Mutex<Status>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            runner: Mutex::new(None),
            status: Mutex::new(Status {
                phase: "stopped".into(),
                detail: "Aether is idle. Nothing is proxied.".into(),
                since: now_ms(),
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: String,
    pub detail: String,
    pub since: u64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct LogEvent {
    stream: &'static str,
    line: String,
    ts: u64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StatsEvent {
    up: String,
    down: String,
    uptime: String,
    uptime_secs: u64,
    up_bytes: u64,
    down_bytes: u64,
    /// Bytes per second since the previous sample, so an idle tunnel visibly reads zero
    /// instead of repeating the same running total.
    up_rate: u64,
    down_rate: u64,
}

pub fn start(
    app: &AppHandle,
    settings: &Settings,
    binary_path: Option<&str>,
) -> Result<(), String> {
    // Android has no child process to spawn: the engine is linked into the app and the
    // system VPN carries the traffic. `binary_path` is a desktop concept and is ignored.
    #[cfg(target_os = "android")]
    {
        let _ = binary_path;
        return crate::android::start(app, settings);
    }

    #[cfg(not(target_os = "android"))]
    start_desktop(app, settings, binary_path)
}

#[cfg(not(target_os = "android"))]
fn start_desktop(
    app: &AppHandle,
    settings: &Settings,
    binary_path: Option<&str>,
) -> Result<(), String> {
    {
        let state = app.state::<AppState>();
        let mut guard = state.runner.lock().map_err(|_| "Internal state error.")?;
        if let Some(runner) = guard.as_mut() {
            match runner.child.try_wait() {
                Ok(None) => return Err("The tunnel is already running.".into()),
                _ => *guard = None,
            }
        }
    }

    let resolved = binary::resolve(app, binary_path).ok_or_else(|| {
        "The engine is not installed. Open Setup and download it, or point Aether - Client at a binary \
         you built."
            .to_string()
    })?;
    let env = fields::env_vars(settings)?;
    let socks = fields::socks_addr(settings)?;

    if std::net::TcpListener::bind(socks).is_err() {
        return Err(format!(
            "{socks} is already in use. Stop whatever is listening there, or choose another port \
             on the Connection view."
        ));
    }

    let cwd = binary::data_dir(app)?;
    let mut command = Command::new(&resolved.path);
    command
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // The GUI is the source of truth. Do not let a stray shell profile silently change
    // behaviour; `--upstream` is the supported way to use a proxy.
    for (key, _) in std::env::vars_os() {
        let key_text = key.to_string_lossy();
        if key_text.starts_with("AETHER_") || key_text == "RUST_LOG" || is_proxy_env(&key_text) {
            command.env_remove(&key);
        }
    }
    for (key, value) in env {
        command.env(key, value);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let mut child = command.spawn().map_err(|error| {
        format!(
            "Could not start {}: {error}. If macOS blocked it, remove the quarantine flag or \
             download the engine again from Setup.",
            resolved.path.display()
        )
    })?;

    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    {
        let state = app.state::<AppState>();
        let mut guard = state.runner.lock().map_err(|_| "Internal state error.")?;
        *guard = Some(Runner {
            child,
            pid,
            socks,
            started: Instant::now(),
            stop_requested: false,
            stop_at: None,
            connected: false,
            last_up: String::new(),
            last_down: String::new(),
            up_bytes: 0,
            down_bytes: 0,
            sampled_at: Instant::now(),
            sampled_up: 0,
            sampled_down: 0,
            up_rate: 0,
            down_rate: 0,
        });
    }

    if let Some(reader) = stdout {
        spawn_reader(app.clone(), reader, "stdout");
    }
    if let Some(reader) = stderr {
        spawn_reader(app.clone(), reader, "stderr");
    }

    set_status(
        app,
        "starting",
        &format!(
            "Starting Aether on {}. Discovering a route…",
            display_socks(socks)
        ),
    );
    spawn_monitor(app.clone());
    Ok(())
}

pub fn stop(app: &AppHandle) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        return crate::android::stop(app);
    }

    #[cfg(not(target_os = "android"))]
    stop_desktop(app)
}

#[cfg(not(target_os = "android"))]
fn stop_desktop(app: &AppHandle) -> Result<(), String> {
    let pid = {
        let state = app.state::<AppState>();
        let mut guard = state.runner.lock().map_err(|_| "Internal state error.")?;
        match guard.as_mut() {
            None => {
                drop(guard);
                set_status(app, "stopped", "Aether is idle. Nothing is proxied.");
                return Ok(());
            }
            Some(runner) => {
                if runner.stop_requested {
                    return Ok(());
                }
                runner.stop_requested = true;
                runner.stop_at = Some(Instant::now());
                runner.pid
            }
        }
    };

    set_status(app, "stopping", "Closing the tunnel cleanly…");
    signal_stop(pid);
    Ok(())
}

pub fn status(app: &AppHandle) -> Status {
    let state = app.state::<AppState>();
    state
        .status
        .lock()
        .map(|value| value.clone())
        .unwrap_or(Status {
            phase: "stopped".into(),
            detail: "Aether is idle. Nothing is proxied.".into(),
            since: now_ms(),
        })
}

pub fn is_running(app: &AppHandle) -> bool {
    #[cfg(target_os = "android")]
    {
        let _ = app;
        return crate::android::is_running();
    }

    #[cfg(not(target_os = "android"))]
    {
        let state = app.state::<AppState>();
        let Ok(mut guard) = state.runner.lock() else {
            return false;
        };
        match guard.as_mut() {
            Some(runner) => matches!(runner.child.try_wait(), Ok(None)),
            None => false,
        }
    }
}

/// Called when the window is closing. Two seconds to leave quietly, then force.
pub fn shutdown(app: &AppHandle) {
    #[cfg(target_os = "android")]
    {
        crate::android::shutdown(app);
        return;
    }

    #[cfg(not(target_os = "android"))]
    shutdown_desktop(app);
}

#[cfg(not(target_os = "android"))]
fn shutdown_desktop(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Ok(mut guard) = state.runner.lock() else {
        return;
    };
    let Some(mut runner) = guard.take() else {
        return;
    };
    signal_stop(runner.pid);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = runner.child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    force_kill(&mut runner);
    let _ = runner.child.wait();
}

fn spawn_reader<R: Read + Send + 'static>(app: AppHandle, reader: R, stream: &'static str) {
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            let Ok(line) = line else {
                break;
            };
            let _ = app.emit(
                "tunnel-log",
                LogEvent {
                    stream,
                    line: line.clone(),
                    ts: now_ms(),
                },
            );
            inspect_line(&app, &line);
        }
    });
}

fn inspect_line(app: &AppHandle, line: &str) {
    if let Some((up, down, _)) = parse_stats(line) {
        let up_bytes = parse_bytes(up);
        let down_bytes = parse_bytes(down);
        let state = app.state::<AppState>();
        let Ok(mut guard) = state.runner.lock() else {
            return;
        };
        if let Some(runner) = guard.as_mut() {
            let elapsed = runner.sampled_at.elapsed().as_secs_f64();
            // The engine reports every couple of seconds by default. Sampling the delta
            // over that interval, instead of the interface's faster tick, keeps the rate
            // honest and stops it flickering between a spike and zero.
            if elapsed >= 0.5 {
                runner.up_rate = transfer_rate(up_bytes, runner.sampled_up, elapsed);
                runner.down_rate = transfer_rate(down_bytes, runner.sampled_down, elapsed);
                runner.sampled_at = Instant::now();
                runner.sampled_up = up_bytes;
                runner.sampled_down = down_bytes;
            }
            runner.last_up = up.to_string();
            runner.last_down = down.to_string();
            runner.up_bytes = up_bytes;
            runner.down_bytes = down_bytes;
        }
        // The one-second monitor publishes the readout (with rates). The line itself is
        // still forwarded to the activity log, where the interface folds it into one row.
    }

    if line.contains("socks5 server listening on") && !line.contains("http proxy") {
        set_status(
            app,
            "connected",
            "The SOCKS5 proxy is live. Point your apps at it.",
        );
    }
}

enum Poll {
    Gone,
    Exited { requested: bool, code: Option<i32> },
    Running(Snapshot),
}

struct Snapshot {
    socks: SocketAddr,
    uptime: Duration,
    up: String,
    down: String,
    up_bytes: u64,
    down_bytes: u64,
    up_rate: u64,
    down_rate: u64,
    connected: bool,
    stopping: bool,
}

fn poll(app: &AppHandle) -> Poll {
    let state = app.state::<AppState>();
    let Ok(mut guard) = state.runner.lock() else {
        return Poll::Gone;
    };
    let Some(runner) = guard.as_mut() else {
        return Poll::Gone;
    };

    match runner.child.try_wait() {
        Ok(Some(exit)) => {
            let requested = runner.stop_requested;
            let code = exit.code();
            *guard = None;
            Poll::Exited { requested, code }
        }
        Ok(None) => {
            if runner.stop_requested {
                if runner.stop_at.is_none() {
                    runner.stop_at = Some(Instant::now());
                }
                if runner
                    .stop_at
                    .map(|at| at.elapsed() >= Duration::from_secs(5))
                    .unwrap_or(false)
                {
                    force_kill(runner);
                }
            }
            Poll::Running(Snapshot {
                socks: runner.socks,
                uptime: runner.started.elapsed(),
                up: runner.last_up.clone(),
                down: runner.last_down.clone(),
                up_bytes: runner.up_bytes,
                down_bytes: runner.down_bytes,
                up_rate: runner.up_rate,
                down_rate: runner.down_rate,
                connected: runner.connected,
                stopping: runner.stop_requested,
            })
        }
        Err(_) => Poll::Running(Snapshot {
            socks: runner.socks,
            uptime: runner.started.elapsed(),
            up: runner.last_up.clone(),
            down: runner.last_down.clone(),
            up_bytes: runner.up_bytes,
            down_bytes: runner.down_bytes,
            up_rate: runner.up_rate,
            down_rate: runner.down_rate,
            connected: runner.connected,
            stopping: runner.stop_requested,
        }),
    }
}

fn spawn_monitor(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last_probe = Instant::now() - Duration::from_secs(2);
        let mut last_tick = Instant::now() - Duration::from_secs(2);

        loop {
            std::thread::sleep(Duration::from_millis(400));

            match poll(&app) {
                Poll::Gone => break,
                Poll::Exited { requested, code } => {
                    crate::tun::stop_quiet(&app);
                    if requested {
                        set_status(&app, "stopped", "Disconnected. Nothing is proxied.");
                    } else if code == Some(0) {
                        set_status(&app, "stopped", "Aether exited.");
                    } else {
                        let detail = match code {
                            Some(code) => format!(
                                "Aether exited unexpectedly (code {code}). Check the activity log."
                            ),
                            None => "Aether was stopped by the system. Check the activity log."
                                .to_string(),
                        };
                        set_status(&app, "error", &detail);
                    }
                    let _ = app.emit(
                        "tunnel-end",
                        serde_json::json!({ "code": code, "requested": requested }),
                    );
                    break;
                }
                Poll::Running(snapshot) => {
                    if last_probe.elapsed() >= Duration::from_secs(1) {
                        last_probe = Instant::now();
                        if !snapshot.connected && probe(snapshot.socks) {
                            mark_connected(&app);
                            if !snapshot.stopping {
                                set_status(
                                    &app,
                                    "connected",
                                    &format!(
                                        "The SOCKS5 proxy is live on {}.",
                                        display_socks(snapshot.socks)
                                    ),
                                );
                            }
                        }
                    }

                    if last_tick.elapsed() >= Duration::from_secs(1) {
                        last_tick = Instant::now();
                        let _ = app.emit(
                            "tunnel-stats",
                            StatsEvent {
                                up: if snapshot.up.is_empty() {
                                    "0 B".into()
                                } else {
                                    snapshot.up
                                },
                                down: if snapshot.down.is_empty() {
                                    "0 B".into()
                                } else {
                                    snapshot.down
                                },
                                uptime: format_uptime(snapshot.uptime.as_secs()),
                                uptime_secs: snapshot.uptime.as_secs(),
                                up_bytes: snapshot.up_bytes,
                                down_bytes: snapshot.down_bytes,
                                up_rate: snapshot.up_rate,
                                down_rate: snapshot.down_rate,
                            },
                        );
                    }
                }
            }
        }
    });
}

fn mark_connected(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Ok(mut guard) = state.runner.lock() else {
        return;
    };
    if let Some(runner) = guard.as_mut() {
        runner.connected = true;
    }
}

fn probe(addr: SocketAddr) -> bool {
    let target = if addr.ip().is_unspecified() {
        match addr {
            SocketAddr::V4(value) => SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), value.port()),
            SocketAddr::V6(value) => SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), value.port()),
        }
    } else {
        addr
    };
    TcpStream::connect_timeout(&target, Duration::from_millis(500)).is_ok()
}

fn display_socks(addr: SocketAddr) -> String {
    if addr.ip().is_unspecified() {
        match addr {
            SocketAddr::V4(value) => format!("127.0.0.1:{}", value.port()),
            SocketAddr::V6(value) => format!("[::1]:{}", value.port()),
        }
    } else {
        addr.to_string()
    }
}

pub(crate) fn set_status(app: &AppHandle, phase: &str, detail: &str) {
    let state = app.state::<AppState>();
    let Ok(mut guard) = state.status.lock() else {
        return;
    };
    if guard.phase == phase && guard.detail == detail {
        return;
    }
    *guard = Status {
        phase: phase.into(),
        detail: detail.into(),
        since: now_ms(),
    };
    let event = guard.clone();
    drop(guard);
    let _ = app.emit("tunnel-state", event);
}

fn parse_stats(line: &str) -> Option<(&str, &str, &str)> {
    let rest = line.split("[=] up ").nth(1)?;
    let (up, rest) = rest.split_once(" down ")?;
    let (down, uptime) = rest.split_once(" uptime ")?;
    Some((up.trim(), down.trim(), uptime.trim()))
}

fn parse_bytes(value: &str) -> u64 {
    let mut parts = value.split_whitespace();
    let Some(number) = parts.next().and_then(|raw| raw.parse::<f64>().ok()) else {
        return 0;
    };
    let factor = match parts.next().unwrap_or("B") {
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    (number * factor) as u64
}

fn format_uptime(seconds: u64) -> String {
    let (days, hours, minutes, secs) = (
        seconds / 86_400,
        (seconds % 86_400) / 3600,
        (seconds % 3600) / 60,
        seconds % 60,
    );
    if days > 0 {
        format!("{days}d {hours:02}:{minutes:02}:{secs:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{secs:02}")
    }
}

/// Bytes per second between two counter readings. Counters restart with a new engine, so a
/// smaller reading is treated as a fresh window rather than a huge negative rate.
fn transfer_rate(bytes: u64, previous: u64, elapsed: f64) -> u64 {
    if elapsed <= 0.0 || bytes < previous {
        return 0;
    }
    ((bytes - previous) as f64 / elapsed) as u64
}

fn is_proxy_env(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "http_proxy" | "https_proxy" | "all_proxy" | "no_proxy"
    )
}

#[cfg(unix)]
fn signal_stop(pid: u32) {
    let group = unsafe { libc::kill(-(pid as i32), libc::SIGINT) };
    if group != 0 {
        unsafe {
            libc::kill(pid as i32, libc::SIGINT);
        }
    }
}

#[cfg(windows)]
fn signal_stop(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T"])
        .status();
}

#[cfg(unix)]
fn force_kill(runner: &mut Runner) {
    unsafe {
        libc::kill(-(runner.pid as i32), libc::SIGKILL);
    }
    let _ = runner.child.kill();
}

#[cfg(windows)]
fn force_kill(runner: &mut Runner) {
    let _ = Command::new("taskkill")
        .args(["/PID", &runner.pid.to_string(), "/T", "/F"])
        .status();
    let _ = runner.child.kill();
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_line_is_split_into_totals() {
        let line = "[=] up 70 B down 1.1 KiB uptime 00:01:02";
        assert_eq!(
            parse_stats(line),
            Some(("70 B", "1.1 KiB", "00:01:02"))
        );
        assert_eq!(parse_bytes("1.1 KiB"), 1126);
    }

    #[test]
    fn rates_follow_the_counter_delta() {
        assert_eq!(transfer_rate(2_000, 1_000, 2.0), 500);
        assert_eq!(transfer_rate(1_000, 1_000, 1.0), 0);
        // A restarted engine resets its counters; that is zero, not a negative rate.
        assert_eq!(transfer_rate(10, 5_000, 1.0), 0);
        assert_eq!(transfer_rate(10, 0, 0.0), 0);
    }

    #[test]
    fn uptime_is_readable_by_people() {
        assert_eq!(format_uptime(0), "00:00:00");
        assert_eq!(format_uptime(3_661), "01:01:01");
        assert_eq!(format_uptime(90_061), "1d 01:01:01");
    }
}
