//! Android system VPN.
//!
//! The engine is linked into this build, so it runs in the app process and serves its
//! usual SOCKS5 listener on loopback. Android gives a `VpnService` its tun file descriptor;
//! `netstack-smoltcp` terminates the TCP and UDP flows that arrive on that descriptor and
//! this module dials each one through the engine. The app itself is excluded from the VPN
//! (see `AetherVpnService`), otherwise the engine's own sockets would be captured and the
//! tunnel would loop into itself.
//!
//! Kotlin owns the consent flow and the service lifecycle. It calls the JNI entry points at
//! the bottom of this file once `establish()` returns a descriptor.

use std::collections::HashMap;
use std::fs::File;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream as StdTcpStream};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use jni::objects::{GlobalRef, JClass, JString, JValue, JValueOwned};
use jni::sys::{jboolean, jint, jlong, jlongArray, JNI_FALSE, JNI_TRUE};
use jni::{JNIEnv, JavaVM};
use netstack_smoltcp::udp::UdpMsg;
use netstack_smoltcp::{Stack, StackBuilder, TcpListener, UdpSocket as VpnUdpSocket};
use serde_json::json;
use tauri::{AppHandle, Emitter};
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::binary;
use crate::fields::{self, Settings};
use crate::tunnel;

/// The engine opens its listener a moment before it has a route. The wait is generous
/// because the first run also registers an identity with the WARP API.
const LISTENER_WAIT: Duration = Duration::from_secs(90);
/// The consent dialog stays up until the person answers. Give them time to read it.
const CONSENT_WAIT: Duration = Duration::from_secs(180);
const TUN_MTU: usize = 1500;
const VPN_IPV4: &str = "10.111.0.2";
/// Netd asks the advertised resolver on this port; see [`dns_over_tcp`].
const DNS_PORT: u16 = 53;
const DNS_WAIT: Duration = Duration::from_secs(10);

struct Running {
    engine: tauri::async_runtime::JoinHandle<()>,
    bridge: Option<tauri::async_runtime::JoinHandle<()>>,
    stats: Option<tauri::async_runtime::JoinHandle<()>>,
    socks: SocketAddr,
    stopping: bool,
}

static STATE: Mutex<Option<Running>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Bumped for each start, so a readiness watcher left over from a previous run cannot report
/// the next one connected.
static RUN_EPOCH: AtomicU64 = AtomicU64::new(0);
/// A Quick Settings request that the web view has not consumed yet. The activity may arrive
/// before the interface has mounted, so the action waits here instead of being dropped.
static QUICK_ACTION: Mutex<Option<String>> = Mutex::new(None);
static LOG_APP: OnceLock<AppHandle> = OnceLock::new();
/// `AetherVpn` resolved through the app's own class loader. A thread this process attaches
/// later cannot `FindClass` an application class — the lookup would only see the system
/// loader and fail with `ClassNotFoundException` — so the class is cached once, at setup.
static VPN_CLASS: OnceLock<GlobalRef> = OnceLock::new();

/// Engine progress is normally written to stderr, which Android discards for an app. When
/// this logger is installed the engine's `try_init` keeps its hands off it and every line
/// reaches the activity console instead.
struct EventLogger;

impl log::Log for EventLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // The engine's `AETHER_LOG_LEVEL` (the client's Log level option) decides how much
        // reaches the activity console; `configure` sets the level just before it starts.
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let Some(app) = LOG_APP.get() else {
            return;
        };
        let _ = app.emit(
            "tunnel-log",
            json!({
                "stream": "stdout",
                "line": record.args().to_string(),
                "ts": now_ms(),
            }),
        );
    }

    fn flush(&self) {}
}

static LOGGER: EventLogger = EventLogger;

pub fn install_logger() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
}

pub fn attach(app: AppHandle) {
    let _ = LOG_APP.set(app);
    // Resolve the Kotlin companion once, while the thread that called into Rust still has
    // the application class loader. See `VPN_CLASS` for why this cannot wait.
    let _ = with_android(|env, context| {
        let class = vpn_class(env, context)?;
        let _ = VPN_CLASS.set(class);
        Ok(())
    });
}

pub fn start(
    app: &AppHandle,
    settings: &Settings,
    routing: crate::VpnRouting,
) -> Result<(), String> {
    let (routing_mode, routing_packages) = normalize_routing(&routing)?;
    // Validate the listen address before touching RUNNING: a bad address must leave the
    // app stopped, not claim a tunnel is already up.
    let socks = fields::socks_addr(settings)?;
    {
        // Serialize the claim against a starting automatic check on every platform.
        let _gate = crate::START_GATE
            .lock()
            .map_err(|_| "Internal state error.".to_string())?;
        if crate::auto_check::is_active() {
            return Err("A connection check is running. Stop it before starting the VPN.".into());
        }
        if RUNNING.swap(true, Ordering::SeqCst) {
            return Err("The tunnel is already running.".into());
        }
        if crate::auto_check::is_active() {
            RUNNING.store(false, Ordering::SeqCst);
            return Err("A connection check is running. Stop it before starting the VPN.".into());
        }
    }
    RUN_EPOCH.fetch_add(1, Ordering::SeqCst);
    if let Err(error) = configure(app, settings) {
        RUNNING.store(false, Ordering::SeqCst);
        return Err(error);
    }

    let probe = crate::loopback_target(socks);
    if std::net::TcpListener::bind(probe).is_err() {
        RUNNING.store(false, Ordering::SeqCst);
        return Err(format!(
            "{probe} is already in use. Stop whatever is listening there, or choose another port."
        ));
    }

    let engine = spawn_engine(app.clone());
    {
        let mut guard = STATE.lock().map_err(|_| "Internal state error.")?;
        *guard = Some(Running {
            engine,
            bridge: None,
            stats: None,
            socks,
            stopping: false,
        });
    }

    tunnel::set_status(
        app,
        "starting",
        "Starting the built-in engine. Discovering a route…",
    );

    let waiter = app.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + LISTENER_WAIT;
        let target = crate::loopback_target(socks);
        loop {
            if !RUNNING.load(Ordering::SeqCst) {
                return;
            }
            if StdTcpStream::connect_timeout(&target, Duration::from_millis(400)).is_ok() {
                break;
            }
            if Instant::now() >= deadline {
                fail(
                    &waiter,
                    "The engine did not open its SOCKS5 port. Check the activity log.",
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(300));
        }

        // Consent is an interactive dialog: `start` returns false until the system has
        // granted it, so keep asking. The user sees the prompt at most once.
        let consent_by = Instant::now() + CONSENT_WAIT;
        loop {
            if !RUNNING.load(Ordering::SeqCst) {
                return;
            }
            match kotlin_start_vpn(socks.port(), &routing_mode, &routing_packages) {
                Ok(true) => break,
                Ok(false) => {}
                Err(error) => {
                    fail(&waiter, &error);
                    return;
                }
            }
            if Instant::now() >= consent_by {
                fail(
                    &waiter,
                    "The VPN permission was not granted. Press Start and allow the request.",
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });

    Ok(())
}

pub fn stop(app: &AppHandle) -> Result<(), String> {
    // The service can outlive `RUNNING` (a failed start, for instance), and only closing its
    // tun descriptor takes the system VPN down, so always ask it to stop rather than trusting
    // the flag alone.
    if RUNNING.load(Ordering::SeqCst) {
        tunnel::set_status(app, "stopping", "Closing the tunnel cleanly…");
    }
    if let Err(error) = kotlin_stop_vpn() {
        log::debug!("[vpn] the service was already gone: {error}");
    }
    stop_internal(app, "Disconnected. Nothing is proxied.");
    Ok(())
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Takes the tile's pending request, if any. The interface calls this on boot, on focus and
/// after the `quick-action` event, so a request survives either ordering.
pub fn take_quick_action() -> Option<String> {
    QUICK_ACTION.lock().ok().and_then(|mut guard| guard.take())
}

pub fn shutdown(app: &AppHandle) {
    // Closing the window has to take a lingering VPN down too, not only a tunnel that still
    // reports running.
    let _ = kotlin_stop_vpn();
    stop_internal(app, "Aether is idle. Nothing is proxied.");
}

/// Validates the per-app choice before any engine state is touched. Package names are
/// intentionally filtered to the Android package alphabet; uninstalled packages are left
/// for Kotlin to skip so a stale selection never blocks the VPN.
fn normalize_routing(routing: &crate::VpnRouting) -> Result<(String, Vec<String>), String> {
    let mode = match routing.mode.trim().to_ascii_lowercase().as_str() {
        "" | "all" => "all",
        "only" => "only",
        "except" => "except",
        other => {
            return Err(format!(
                "Unknown app routing mode '{other}'. Choose all, only or except."
            ))
        }
    };
    let mut packages: Vec<String> = Vec::new();
    for raw in &routing.packages {
        let package = raw.trim();
        if package.is_empty()
            || !package
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_')
        {
            continue;
        }
        if !packages.iter().any(|seen| seen == package) {
            packages.push(package.to_string());
        }
    }
    if mode == "only" && packages.is_empty() {
        return Err("Choose at least one app when only selected apps should use the VPN.".into());
    }
    Ok((mode.to_string(), packages))
}

pub(crate) fn configure(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let data = binary::data_dir(app)?;
    let env = fields::env_vars(settings)?;

    // The engine reads its whole configuration from the environment. Clear anything a
    // previous run left behind so the visible settings are the only source of truth.
    let stale: Vec<std::ffi::OsString> = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| key.to_string_lossy().starts_with("AETHER_"))
        .collect();
    for key in stale {
        std::env::remove_var(key);
    }
    for (key, value) in env {
        std::env::set_var(key, value);
    }

    // The engine writes sibling identity files next to this path. It must be absolute:
    // an Android app's working directory is not writable.
    std::env::set_var("AETHER_CONFIG", data.join("aether.toml"));
    if let Some(dir) = kotlin_native_lib_dir() {
        std::env::set_var("AETHER_NATIVE_LIB_DIR", dir);
    }
    let level = std::env::var("AETHER_LOG_LEVEL")
        .ok()
        .map(|value| match value.trim().to_ascii_lowercase().as_str() {
            "error" => log::LevelFilter::Error,
            "warn" => log::LevelFilter::Warn,
            "debug" => log::LevelFilter::Debug,
            "trace" => log::LevelFilter::Trace,
            _ => log::LevelFilter::Info,
        })
        .unwrap_or(log::LevelFilter::Info);
    log::set_max_level(level);
    let _ = std::env::set_current_dir(&data);
    Ok(())
}

fn spawn_engine(app: AppHandle) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        match aether::run_with(Vec::new()).await {
            Ok(()) => {
                if RUNNING.load(Ordering::SeqCst) {
                    fail(&app, "Aether exited. Check the activity log.");
                }
            }
            Err(error) => {
                if RUNNING.load(Ordering::SeqCst) {
                    fail(&app, &format!("Aether stopped: {error}"));
                }
            }
        }
    })
}

fn fail(app: &AppHandle, detail: &str) {
    let was_running = RUNNING.swap(false, Ordering::SeqCst);
    log::warn!("[vpn] {detail}");
    if was_running {
        let _ = app.emit(
            "tunnel-log",
            json!({ "stream": "stderr", "line": detail, "ts": now_ms() }),
        );
    }
    tunnel::set_status(app, "error", detail);
    let _ = kotlin_stop_vpn();
    stop_state();
}

fn stop_internal(app: &AppHandle, detail: &str) {
    RUNNING.store(false, Ordering::SeqCst);
    stop_state();
    tunnel::set_status(app, "stopped", detail);
}

fn stop_state() {
    let Ok(mut guard) = STATE.lock() else {
        return;
    };
    let Some(mut running) = guard.take() else {
        return;
    };
    running.stopping = true;
    if let Some(stats) = running.stats.take() {
        stats.abort();
    }
    if let Some(bridge) = running.bridge.take() {
        bridge.abort();
    }
    running.engine.abort();
}

fn is_stopping() -> bool {
    STATE
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|running| running.stopping))
        .unwrap_or(true)
}

/// Reports connected only once the engine's SOCKS5 listener answers, which is when a route to a
/// gateway exists. The VPN descriptor and the listener are both up earlier, so the screen would
/// otherwise claim a live tunnel while discovery is still running.
fn watch_serving(app: AppHandle, socks: SocketAddr, epoch: u64) {
    std::thread::spawn(move || {
        while RUNNING.load(Ordering::SeqCst) && RUN_EPOCH.load(Ordering::SeqCst) == epoch {
            if crate::tunnel::socks_answers(socks) {
                if RUNNING.load(Ordering::SeqCst) && RUN_EPOCH.load(Ordering::SeqCst) == epoch {
                    tunnel::set_status_if(
                        &app,
                        "starting",
                        "connected",
                        "Every app now reaches the internet through Aether.",
                    );
                    notify_engine_connected();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

/// Tells the foreground service that the engine has a route, so it can replace the quiet
/// "Connecting" notification with the popup. Best effort: if the service is gone the
/// notification simply stays quiet.
fn notify_engine_connected() {
    let result = with_android(|env, context| {
        let class = load_class(env, context, "aether.client.desktop.AetherVpnService")?;
        env.call_static_method(&class, "engineConnected", "()V", &[])
            .map_err(|error| format!("Could not notify the VPN service: {error}"))?;
        Ok(())
    });
    if let Err(error) = result {
        log::warn!("{error}");
    }
}

fn spawn_stats(app: AppHandle) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        let mut last = aether::stats::snapshot();
        let mut last_at = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if !RUNNING.load(Ordering::SeqCst) {
                break;
            }
            let now = aether::stats::snapshot();
            let seconds = last_at.elapsed().as_secs_f64().max(0.001);
            let up_rate = (now.up.saturating_sub(last.up) as f64 / seconds) as u64;
            let down_rate = (now.down.saturating_sub(last.down) as f64 / seconds) as u64;
            let _ = app.emit(
                "tunnel-stats",
                json!({
                    "up": aether::stats::format_bytes(now.up),
                    "down": aether::stats::format_bytes(now.down),
                    "uptime": aether::stats::format_uptime(now.uptime),
                    "uptimeSecs": now.uptime.as_secs(),
                    "upBytes": now.up,
                    "downBytes": now.down,
                    "upRate": up_rate,
                    "downRate": down_rate,
                }),
            );
            last = now;
            last_at = Instant::now();
        }
    })
}

fn attach_bridge(
    app: &AppHandle,
    fd: RawFd,
    mtu: usize,
) -> Result<tauri::async_runtime::JoinHandle<()>, String> {
    let socks = STATE
        .lock()
        .map_err(|_| "Internal state error.")?
        .as_ref()
        .map(|running| running.socks)
        .ok_or_else(|| "The engine is not running.".to_string())?;

    // Kotlin keeps its own descriptor and may close it whenever the service goes away, so
    // the bridge works on a duplicate. A VpnService descriptor is blocking; AsyncFd needs
    // readiness notifications instead.
    let owned = unsafe { libc::dup(fd) };
    if owned < 0 {
        return Err(format!(
            "Could not duplicate the VPN descriptor: {}",
            std::io::Error::last_os_error()
        ));
    }
    let flags = unsafe { libc::fcntl(owned, libc::F_GETFL) };
    if flags < 0 {
        let error = format!(
            "Could not inspect the VPN descriptor: {}",
            std::io::Error::last_os_error()
        );
        unsafe { libc::close(owned) };
        return Err(error);
    }
    if unsafe { libc::fcntl(owned, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        let error = format!(
            "Could not make the VPN descriptor non-blocking: {}",
            std::io::Error::last_os_error()
        );
        unsafe { libc::close(owned) };
        return Err(error);
    }

    let file = unsafe { File::from_raw_fd(owned) };
    let app = app.clone();
    Ok(tauri::async_runtime::spawn(async move {
        // `AsyncFd` registers the descriptor with the tokio reactor, and this function runs
        // on the Kotlin service thread, which has no reactor. Register inside the task.
        // `File` owns a valid descriptor and `AsyncFd` does not outlive it, so the older
        // constructor is sound here; it is only deprecated for the generic I/O-safety lint.
        #[allow(deprecated)]
        let tun = match AsyncFd::new(file) {
            Ok(tun) => Arc::new(tun),
            Err(error) => {
                if RUNNING.load(Ordering::SeqCst) {
                    fail(
                        &app,
                        &format!("Could not wait on the VPN descriptor: {error}"),
                    );
                }
                return;
            }
        };
        // A clean return means the descriptor or the netstack ended while the tunnel was
        // still meant to be up; that leaves the phone with a VPN interface that goes
        // nowhere, so treat it the same as an error rather than staying "connected".
        match bridge(app.clone(), tun, mtu, socks).await {
            Ok(()) if !is_stopping() && RUNNING.load(Ordering::SeqCst) => {
                fail(&app, "The VPN bridge stopped. Start the tunnel again.");
            }
            Ok(()) => {}
            Err(error) => {
                if !is_stopping() && RUNNING.load(Ordering::SeqCst) {
                    fail(&app, &format!("The VPN bridge stopped: {error}"));
                }
            }
        }
    }))
}

async fn bridge(
    _app: AppHandle,
    tun: Arc<AsyncFd<File>>,
    mtu: usize,
    socks: SocketAddr,
) -> std::io::Result<()> {
    let (stack, runner, udp, tcp) = StackBuilder::default()
        .enable_tcp(true)
        .enable_udp(true)
        .enable_icmp(true)
        .mtu(mtu)
        .stack_buffer_size(2048)
        .tcp_buffer_size(2048)
        .udp_buffer_size(2048)
        .build()?;

    let tcp = tcp.ok_or_else(|| std::io::Error::other("the netstack has no TCP listener"))?;
    let (sink, stream) = stack.split();

    // Every loop lives in this one task. Stopping the tunnel aborts the task, which drops
    // the descriptor, the UDP relay and the netstack together; nothing keeps running into
    // the next start.
    tokio::select! {
        result = read_tun(tun.clone(), sink) => result?,
        result = write_tun(tun, stream) => result?,
        _ = accept_loop(tcp, socks) => {}
        _ = udp_loop_opt(udp, socks) => {}
        _ = runner_opt(runner) => {}
    }
    Ok(())
}

async fn udp_loop_opt(udp: Option<VpnUdpSocket>, socks: SocketAddr) {
    if let Some(udp) = udp {
        udp_loop(udp, socks).await;
    }
}

async fn runner_opt(runner: Option<netstack_smoltcp::Runner>) {
    if let Some(runner) = runner {
        let _ = runner.await;
    }
}

async fn read_tun(
    tun: Arc<AsyncFd<File>>,
    mut sink: SplitSink<Stack, Vec<u8>>,
) -> std::io::Result<()> {
    let mut buf = vec![0u8; 65_536];
    loop {
        let mut guard = tun.readable().await?;
        match guard.try_io(|inner| {
            let read = unsafe {
                libc::read(
                    inner.as_raw_fd(),
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf.len(),
                )
            };
            if read < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(read as usize)
            }
        }) {
            Ok(Ok(0)) => return Ok(()),
            Ok(Ok(read)) => {
                if sink.send(buf[..read].to_vec()).await.is_err() {
                    return Ok(());
                }
            }
            Ok(Err(error)) => return Err(error),
            Err(_would_block) => {}
        }
    }
}

async fn write_tun(tun: Arc<AsyncFd<File>>, mut stream: SplitStream<Stack>) -> std::io::Result<()> {
    while let Some(packet) = stream.next().await {
        let packet = packet?;
        loop {
            let mut guard = tun.writable().await?;
            match guard.try_io(|inner| {
                let written = unsafe {
                    libc::write(
                        inner.as_raw_fd(),
                        packet.as_ptr().cast::<libc::c_void>(),
                        packet.len(),
                    )
                };
                if written < 0 {
                    Err(std::io::Error::last_os_error())
                } else if written as usize != packet.len() {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "the tun device accepted a partial packet",
                    ))
                } else {
                    Ok(())
                }
            }) {
                Ok(Ok(())) => break,
                Ok(Err(error)) => return Err(error),
                Err(_would_block) => {}
            }
        }
    }
    Ok(())
}

async fn accept_loop(mut listener: TcpListener, socks: SocketAddr) {
    while let Some((mut client, _source, target)) = listener.next().await {
        let socks = crate::loopback_target(socks);
        tauri::async_runtime::spawn(async move {
            match socks_connect(socks, target).await {
                Ok(mut upstream) => {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
                Err(error) => log::warn!("[vpn] {target} could not be dialled: {error}"),
            }
        });
    }
}

async fn socks_connect(socks: SocketAddr, target: SocketAddr) -> std::io::Result<TcpStream> {
    let mut stream = TcpStream::connect(socks).await?;
    stream.set_nodelay(true)?;
    stream.write_all(&[5, 1, 0]).await?;

    let mut greeting = [0u8; 2];
    stream.read_exact(&mut greeting).await?;
    if greeting != [5, 0] {
        return Err(std::io::Error::other(
            "the SOCKS5 proxy refused the anonymous handshake",
        ));
    }

    let mut request = Vec::with_capacity(22);
    request.extend_from_slice(&[5, 1, 0]);
    match target.ip() {
        IpAddr::V4(v4) => {
            request.push(1);
            request.extend_from_slice(&v4.octets());
        }
        IpAddr::V6(v6) => {
            request.push(4);
            request.extend_from_slice(&v6.octets());
        }
    }
    request.extend_from_slice(&target.port().to_be_bytes());
    stream.write_all(&request).await?;
    read_reply(&mut stream).await?;
    Ok(stream)
}

async fn read_reply(stream: &mut TcpStream) -> std::io::Result<SocketAddr> {
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Err(std::io::Error::other("not a SOCKS5 reply"));
    }
    if head[1] != 0 {
        return Err(std::io::Error::other(format!(
            "the SOCKS5 proxy answered {:#04x}",
            head[1]
        )));
    }

    let ip = match head[3] {
        1 => {
            let mut octets = [0u8; 4];
            stream.read_exact(&mut octets).await?;
            IpAddr::V4(Ipv4Addr::from(octets))
        }
        4 => {
            let mut octets = [0u8; 16];
            stream.read_exact(&mut octets).await?;
            IpAddr::V6(Ipv6Addr::from(octets))
        }
        3 => {
            let mut length = [0u8; 1];
            stream.read_exact(&mut length).await?;
            let mut name = vec![0u8; length[0] as usize];
            stream.read_exact(&mut name).await?;
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        }
        other => {
            return Err(std::io::Error::other(format!(
                "unknown SOCKS5 address type {other}"
            )))
        }
    };

    let mut port = [0u8; 2];
    stream.read_exact(&mut port).await?;
    Ok(SocketAddr::new(ip, u16::from_be_bytes(port)))
}

struct SocksUdp {
    /// The association lives as long as this control connection.
    _control: TcpStream,
    socket: tokio::net::UdpSocket,
    relay: SocketAddr,
}

impl SocksUdp {
    async fn connect(socks: SocketAddr) -> std::io::Result<Self> {
        let mut control = TcpStream::connect(crate::loopback_target(socks)).await?;
        control.write_all(&[5, 1, 0]).await?;
        let mut greeting = [0u8; 2];
        control.read_exact(&mut greeting).await?;
        if greeting != [5, 0] {
            return Err(std::io::Error::other(
                "the SOCKS5 proxy refused the anonymous handshake",
            ));
        }

        // UDP ASSOCIATE from an unspecified address lets the proxy choose the relay.
        control.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        let mut relay = read_reply(&mut control).await?;
        if relay.ip().is_unspecified() {
            relay.set_ip(IpAddr::V4(Ipv4Addr::LOCALHOST));
        }
        if relay.port() == 0 {
            return Err(std::io::Error::other(
                "the SOCKS5 proxy did not open a UDP relay",
            ));
        }

        let socket = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
        Ok(Self {
            _control: control,
            socket,
            relay,
        })
    }

    async fn send(&self, target: SocketAddr, payload: &[u8]) -> std::io::Result<()> {
        let mut packet = Vec::with_capacity(22 + payload.len());
        packet.extend_from_slice(&[0, 0, 0]);
        match target.ip() {
            IpAddr::V4(v4) => {
                packet.push(1);
                packet.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                packet.push(4);
                packet.extend_from_slice(&v6.octets());
            }
        }
        packet.extend_from_slice(&target.port().to_be_bytes());
        packet.extend_from_slice(payload);
        self.socket.send_to(&packet, self.relay).await.map(|_| ())
    }
}

fn parse_udp_reply(buf: &[u8]) -> Option<(SocketAddr, &[u8])> {
    if buf.len() < 4 {
        return None;
    }
    let mut pos = 4;
    let ip = match buf[3] {
        1 => {
            let octets: [u8; 4] = buf.get(pos..pos + 4)?.try_into().ok()?;
            pos += 4;
            IpAddr::V4(Ipv4Addr::from(octets))
        }
        4 => {
            let octets: [u8; 16] = buf.get(pos..pos + 16)?.try_into().ok()?;
            pos += 16;
            IpAddr::V6(Ipv6Addr::from(octets))
        }
        // A domain in a reply has no matching app flow, so it cannot be routed back.
        _ => return None,
    };
    let port_bytes: [u8; 2] = buf.get(pos..pos + 2)?.try_into().ok()?;
    pos += 2;
    let port = u16::from_be_bytes(port_bytes);
    Some((SocketAddr::new(ip, port), buf.get(pos..)?))
}

async fn udp_loop(udp: VpnUdpSocket, socks: SocketAddr) {
    let (mut read, mut write) = udp.split();
    // A transport that can only reach the internet over TCP — the MASQUE modes on this
    // build — refuses the association. DNS still has to work, so the loop keeps running
    // and carries port 53 over TCP; the rest of the UDP traffic is dropped.
    let relay = match SocksUdp::connect(socks).await {
        Ok(relay) => Some(Arc::new(relay)),
        Err(error) => {
            log::warn!("[vpn] UDP is limited to DNS: {error}");
            None
        }
    };
    let flows: Arc<Mutex<HashMap<SocketAddr, SocketAddr>>> = Arc::new(Mutex::new(HashMap::new()));
    // Answers produced by the DNS tasks, so `write` stays in one place.
    let (answers, mut answered) = tokio::sync::mpsc::channel::<UdpMsg>(64);

    let send_relay = relay.clone();
    let send_flows = flows.clone();
    let dns_answers = answers.clone();
    tauri::async_runtime::spawn(async move {
        while let Some((payload, local, remote)) = read.next().await {
            if payload.is_empty() {
                continue;
            }
            if remote.port() == DNS_PORT {
                let socks = crate::loopback_target(socks);
                let answers = dns_answers.clone();
                tauri::async_runtime::spawn(async move {
                    match dns_over_tcp(socks, remote, &payload).await {
                        Ok(answer) => {
                            let _ = answers.send((answer, local, remote)).await;
                        }
                        Err(error) => log::debug!("[vpn] DNS for {remote} failed: {error}"),
                    }
                });
                continue;
            }
            if let Ok(mut guard) = send_flows.lock() {
                guard.insert(remote, local);
            }
            match send_relay.as_ref() {
                Some(relay) => {
                    if let Err(error) = relay.send(remote, &payload).await {
                        log::debug!("[vpn] UDP to {remote} failed: {error}");
                    }
                }
                None => log::debug!("[vpn] UDP to {remote} dropped: this transport is TCP only"),
            }
        }
    });

    let mut buf = vec![0u8; 65_535];
    loop {
        tokio::select! {
            answer = answered.recv() => {
                let Some((payload, local, remote)) = answer else {
                    break;
                };
                if write.send((payload, local, remote)).await.is_err() {
                    break;
                }
            }
            source = async {
                match relay.as_ref() {
                    Some(relay) => relay.socket.recv_from(&mut buf).await,
                    // No association: only the DNS tasks above ever answer.
                    None => std::future::pending().await,
                }
            } => {
                let Ok((read, _)) = source else {
                    log::debug!("[vpn] UDP relay read failed");
                    break;
                };
                let Some((remote, payload)) = parse_udp_reply(&buf[..read]) else {
                    continue;
                };
                let local = flows
                    .lock()
                    .ok()
                    .and_then(|guard| guard.get(&remote).copied());
                let Some(local) = local else {
                    continue;
                };
                if write
                    .send((payload.to_vec(), local, remote))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }
}

/// DNS over the stream protocol, for transports that cannot carry a UDP association.
///
/// A resolver is normally asked over UDP; netd sends the query to the address the VPN
/// advertises. The TCP form of the same protocol is identical apart from the two-byte length
/// in front of the message, and the engine's SOCKS listener always carries TCP.
async fn dns_over_tcp(
    socks: SocketAddr,
    server: SocketAddr,
    query: &[u8],
) -> std::io::Result<Vec<u8>> {
    let length = u16::try_from(query.len())
        .map_err(|_| std::io::Error::other("the DNS query is too long for TCP"))?;
    let exchange = async {
        let mut stream = socks_connect(socks, server).await?;
        stream.write_all(&length.to_be_bytes()).await?;
        stream.write_all(query).await?;
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).await?;
        let mut answer = vec![0u8; u16::from_be_bytes(head) as usize];
        stream.read_exact(&mut answer).await?;
        Ok::<Vec<u8>, std::io::Error>(answer)
    };
    match tokio::time::timeout(DNS_WAIT, exchange).await {
        Ok(answer) => answer,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "the DNS server did not answer over TCP",
        )),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn with_android<T>(
    work: impl FnOnce(&mut JNIEnv, &jni::objects::JObject) -> Result<T, String>,
) -> Result<T, String> {
    let context = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }
        .map_err(|error| format!("Could not reach the Android VM: {error}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| format!("Could not attach to the Android VM: {error}"))?;
    // The context stored by tao is a global reference, so it stays valid here.
    let object = unsafe { jni::objects::JObject::from_raw(context.context().cast()) };
    let result = work(&mut env, &object);
    // A failed call leaves a pending exception in the VM; returning to Java with one still
    // awaiting handling aborts the process. Print it for logcat, then drop it.
    if matches!(env.exception_check(), Ok(true)) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    result
}

/// Resolves an application class through the context's own class loader, so the lookup
/// works from any thread and does not depend on the calling class.
fn load_class(
    env: &mut JNIEnv,
    context: &jni::objects::JObject,
    class: &str,
) -> Result<GlobalRef, String> {
    let loader = env
        .call_method(context, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
        .and_then(|value| value.l())
        .map_err(|error| format!("Could not reach the app class loader: {error}"))?;
    let name = env.new_string(class).map_err(|error| error.to_string())?;
    let found = env
        .call_method(
            &loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name)],
        )
        .and_then(|value| value.l())
        .map_err(|error| format!("Could not load {class}: {error}"))?;
    env.new_global_ref(&found)
        .map_err(|error| format!("Could not keep {class}: {error}"))
}

/// Resolves `aether.client.desktop.AetherVpn` through the context's own class loader.
fn vpn_class(env: &mut JNIEnv, context: &jni::objects::JObject) -> Result<GlobalRef, String> {
    load_class(env, context, "aether.client.desktop.AetherVpn")
}

/// Writes text to the system clipboard. The WebView's clipboard API is refused inside this
/// shell even during a real tap, so the Copy action goes through Android directly.
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    with_android(|env, context| {
        let class = load_class(env, context, "aether.client.desktop.AetherClipboard")?;
        let value = env.new_string(text).map_err(|error| error.to_string())?;
        env.call_static_method(
            &class,
            "copy",
            "(Landroid/content/Context;Ljava/lang/String;)V",
            &[JValue::Object(context), JValue::Object(&value)],
        )
        .map_err(|error| format!("The clipboard refused: {error}"))?;
        Ok(())
    })
}

fn vpn() -> Result<&'static GlobalRef, String> {
    VPN_CLASS
        .get()
        .ok_or_else(|| "The VPN bridge is not ready yet. Start the app again.".to_string())
}

fn kotlin_start_vpn(
    port: u16,
    routing_mode: &str,
    routing_packages: &[String],
) -> Result<bool, String> {
    let class = vpn()?;
    with_android(|env, context| {
        let mode = env
            .new_string(routing_mode)
            .map_err(|error| format!("Could not pass the app routing mode: {error}"))?;
        let packages = env
            .new_string(routing_packages.join("\n"))
            .map_err(|error| format!("Could not pass the selected apps: {error}"))?;
        let args = [
            JValue::Object(context),
            JValue::Int(port as jint),
            JValue::Object(&mode),
            JValue::Object(&packages),
        ];
        let value = env
            .call_static_method(
                class,
                "start",
                "(Landroid/content/Context;ILjava/lang/String;Ljava/lang/String;)Z",
                &args,
            )
            .map_err(|error| format!("Could not start the VPN service: {error}"))?;
        Ok(matches!(value, JValueOwned::Bool(started) if started != 0))
    })
}

/// Lists launchable apps through Android's PackageManager for the per-app picker.
pub fn installed_apps() -> Result<Vec<crate::InstalledApp>, String> {
    let raw = with_android(|env, context| {
        let class = load_class(env, context, "aether.client.desktop.AetherApps")?;
        let value = env
            .call_static_method(
                &class,
                "installed",
                "(Landroid/content/Context;)Ljava/lang/String;",
                &[JValue::Object(context)],
            )
            .map_err(|error| format!("Could not list installed apps: {error}"))?;
        match value {
            JValueOwned::Object(object) if !object.is_null() => {
                let string = JString::from(object);
                let text: String = env
                    .get_string(&string)
                    .map_err(|error| format!("Could not read the app list: {error}"))?
                    .into();
                Ok(text)
            }
            _ => Err("Android returned an empty app list.".to_string()),
        }
    })?;

    #[derive(serde::Deserialize)]
    struct Row {
        package: String,
        label: String,
    }
    let rows: Vec<Row> = serde_json::from_str(&raw)
        .map_err(|error| format!("Could not parse the installed app list: {error}"))?;
    Ok(rows
        .into_iter()
        .map(|row| crate::InstalledApp {
            package: row.package,
            label: row.label,
        })
        .collect())
}

fn kotlin_stop_vpn() -> Result<(), String> {
    let class = vpn()?;
    with_android(|env, context| {
        env.call_static_method(
            class,
            "stop",
            "(Landroid/content/Context;)V",
            &[JValue::Object(context)],
        )
        .map_err(|error| format!("Could not stop the VPN service: {error}"))?;
        Ok(())
    })
}

pub(crate) fn native_lib_dir() -> Option<String> {
    kotlin_native_lib_dir()
}

fn kotlin_native_lib_dir() -> Option<String> {
    let class = vpn().ok()?;
    with_android(|env, context| {
        let value = env
            .call_static_method(
                class,
                "nativeLibDir",
                "(Landroid/content/Context;)Ljava/lang/String;",
                &[JValue::Object(context)],
            )
            .map_err(|error| error.to_string())?;
        match value {
            JValueOwned::Object(object) if !object.is_null() => {
                let string = JString::from(object);
                let text: String = env
                    .get_string(&string)
                    .map_err(|error| error.to_string())?
                    .into();
                Ok(text)
            }
            _ => Err("the native library directory is missing".to_string()),
        }
    })
    .ok()
}

/// Called by `AetherVpnService` once `establish()` returned a descriptor.
#[no_mangle]
pub extern "system" fn Java_aether_client_desktop_AetherVpnNative_startTun(
    _env: JNIEnv,
    _class: JClass,
    fd: jint,
    mtu: jint,
    _socks_port: jint,
) -> jboolean {
    let Some(app) = LOG_APP.get().cloned() else {
        return JNI_FALSE;
    };
    let mtu = if mtu > 0 { mtu as usize } else { TUN_MTU };

    match attach_bridge(&app, fd as RawFd, mtu) {
        Ok(handle) => {
            let stats = spawn_stats(app.clone());
            if let Ok(mut guard) = STATE.lock() {
                if let Some(running) = guard.as_mut() {
                    running.bridge = Some(handle);
                    running.stats = Some(stats);
                }
            }
            let _ = app.emit(
                "tunnel-log",
                json!({
                    "stream": "stdout",
                    "line": format!("[vpn] the system VPN is up ({VPN_IPV4})"),
                    "ts": now_ms(),
                }),
            );
            // The engine binds its SOCKS5 listener before it has found a gateway, so the VPN
            // descriptor being up does not mean the tunnel is ready. Stay on "starting" (the
            // interface shows "Connecting") until the listener actually answers.
            let socks = STATE
                .lock()
                .ok()
                .and_then(|guard| guard.as_ref().map(|running| running.socks));
            match socks {
                Some(socks) => watch_serving(app.clone(), socks, RUN_EPOCH.load(Ordering::SeqCst)),
                None => {
                    tunnel::set_status_if(
                        &app,
                        "starting",
                        "connected",
                        "Every app now reaches the internet through Aether.",
                    );
                    notify_engine_connected();
                }
            }
            JNI_TRUE
        }
        Err(error) => {
            fail(&app, &error);
            JNI_FALSE
        }
    }
}

/// Called when the service is being torn down, including by the system on revoke.
#[no_mangle]
pub extern "system" fn Java_aether_client_desktop_AetherVpnNative_stopTun(
    _env: JNIEnv,
    _class: JClass,
) {
    if let Some(app) = LOG_APP.get().cloned() {
        if RUNNING.load(Ordering::SeqCst) {
            stop_internal(&app, "The VPN was turned off.");
        } else {
            // The engine was already reported stopped (a failure, or an earlier Stop), but
            // the bridge may still hold its copy of the descriptor. Drop it without
            // overwriting the status that explained why.
            stop_state();
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_aether_client_desktop_AetherVpnNative_tunFailed(
    mut env: JNIEnv,
    _class: JClass,
    message: JString,
) {
    let text: String = env
        .get_string(&message)
        .map(|value| value.into())
        .unwrap_or_else(|_| "The VPN could not start.".to_string());
    if let Some(app) = LOG_APP.get().cloned() {
        fail(&app, &text);
    }
}

/// Called by `AetherVpnService` for the notification readout. The counters are the same ones
/// the Run screen sees, so the two readouts cannot drift apart. `[up, down]` in bytes, or an
/// empty array if the counters cannot be read.
#[no_mangle]
pub extern "system" fn Java_aether_client_desktop_AetherVpnNative_tunStats(
    env: JNIEnv,
    _class: JClass,
) -> jlongArray {
    let now = aether::stats::snapshot();
    let values = [now.up as jlong, now.down as jlong];
    let Ok(array) = env.new_long_array(values.len() as i32) else {
        return std::ptr::null_mut();
    };
    if env.set_long_array_region(&array, 0, &values).is_err() {
        return std::ptr::null_mut();
    }
    array.into_raw()
}

/// Called by `MainActivity` when the Quick Settings tile asked for something. The action is
/// kept until the interface consumes it; the event is only a wake-up for a mounted web view.
#[no_mangle]
pub extern "system" fn Java_aether_client_desktop_AetherVpnNative_quickAction(
    mut env: JNIEnv,
    _class: JClass,
    action: JString,
) {
    let text: String = match env.get_string(&action) {
        Ok(value) => value.into(),
        Err(_) => return,
    };
    let action = text.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "connect" | "disconnect" | "open") {
        return;
    }
    if let Ok(mut guard) = QUICK_ACTION.lock() {
        *guard = Some(action.clone());
    }
    if let Some(app) = LOG_APP.get().cloned() {
        let _ = app.emit("quick-action", json!({ "action": action }));
    }
}
