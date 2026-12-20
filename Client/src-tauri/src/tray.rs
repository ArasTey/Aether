//! Desktop status icon and quick actions.
//!
//! This is the desktop counterpart of Android's Quick Settings tile and foreground
//! notification: the tray icon shows the tunnel state in its menu and tooltip, offers
//! Connect/Disconnect and Open Aether, and keeps the tunnel reachable while the window is
//! hidden. Connect is handed to the interface through the same one-shot quick-action
//! queue Android uses, because the engine settings live in the web view.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::{
    menu::{MenuBuilder, MenuItem, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager,
};

const TRAY_ID: &str = "aether-tray";
const STATUS_ID: &str = "tray-status";
const TOGGLE_ID: &str = "tray-toggle";
const OPEN_ID: &str = "tray-open";
const QUIT_ID: &str = "tray-quit";

struct TrayHandles {
    status: MenuItem<tauri::Wry>,
    toggle: MenuItem<tauri::Wry>,
}

static HANDLES: Mutex<Option<TrayHandles>> = Mutex::new(None);
static PENDING_ACTION: Mutex<Option<String>> = Mutex::new(None);
static TRAY_READY: AtomicBool = AtomicBool::new(false);
/// The latest live counters, shown in the tray tooltip like Android's foreground
/// notification readout. Cleared when the tunnel leaves the connected phase.
static LAST_STATS: Mutex<Option<String>> = Mutex::new(None);

/// Builds the tray icon. A failure is written to the diagnostics file and leaves the app
/// running without the tray; closing the window then keeps the original exit behaviour.
pub fn install(app: &AppHandle) {
    let result = (|| -> tauri::Result<()> {
        let status = MenuItemBuilder::with_id(STATUS_ID, "Aether: Idle")
            .enabled(false)
            .build(app)?;
        let toggle = MenuItemBuilder::with_id(TOGGLE_ID, "Connect").build(app)?;
        let open = MenuItemBuilder::with_id(OPEN_ID, "Open Aether").build(app)?;
        let quit = MenuItemBuilder::with_id(QUIT_ID, "Quit Aether").build(app)?;
        let menu = MenuBuilder::new(app)
            .item(&status)
            .separator()
            .item(&toggle)
            .item(&open)
            .separator()
            .item(&quit)
            .build()?;

        let mut builder = TrayIconBuilder::with_id(TRAY_ID)
            .menu(&menu)
            .tooltip("Aether - Client: Idle")
            .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
            .on_tray_icon_event(|tray, event| {
                // macOS opens the attached menu on a left click; Windows and Linux use the
                // click to bring the window back and leave the menu on right click.
                if cfg!(target_os = "macos") {
                    return;
                }
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    show_main(tray.app_handle());
                }
            });
        if let Some(icon) = app.default_window_icon().cloned() {
            builder = builder.icon(icon);
        }
        // On Windows a left click brings the window back; the menu stays on right click.
        // Linux AppIndicator owns left-click behaviour and ignores this setting.
        #[cfg(target_os = "windows")]
        {
            builder = builder
                .show_menu_on_left_click(false)
                .show_menu_on_right_click(true);
        }
        builder.build(app)?;

        if let Ok(mut handles) = HANDLES.lock() {
            *handles = Some(TrayHandles { status, toggle });
        }
        TRAY_READY.store(true, Ordering::SeqCst);
        sync(app);
        Ok(())
    })();

    if let Err(error) = result {
        crate::diagnostics::note(format!("tray: could not install the status icon: {error}"));
    }
}

/// Keeps the tray menu and tooltip in step with the supervisor's phase.
pub fn sync(app: &AppHandle) {
    if !TRAY_READY.load(Ordering::SeqCst) {
        return;
    }
    let phase = crate::tunnel::status(app).phase;
    let label = status_label(&phase);
    let toggle = toggle_label(&phase);
    let enabled = phase != "stopping";
    if phase != "connected" {
        if let Ok(mut stats) = LAST_STATS.lock() {
            *stats = None;
        }
    }

    if let Ok(handles) = HANDLES.lock() {
        if let Some(handles) = handles.as_ref() {
            let _ = handles.status.set_text(format!("Aether: {label}"));
            let _ = handles.toggle.set_text(toggle);
            let _ = handles.toggle.set_enabled(enabled);
        }
    }
    update_tooltip(app, &label);
}

/// Publishes the same uptime, totals and rates the interface and Android notification show.
/// The tray tooltip is readable while the window is hidden.
pub fn sync_stats(
    app: &AppHandle,
    uptime: &str,
    down: &str,
    up: &str,
    down_rate: u64,
    up_rate: u64,
    connected: bool,
) {
    if !connected {
        if let Ok(mut stats) = LAST_STATS.lock() {
            *stats = None;
        }
        return;
    }
    let text = format!(
        "{uptime} · ↓ {down} ({}/s) · ↑ {up} ({}/s)",
        format_rate(down_rate),
        format_rate(up_rate)
    );
    if let Ok(mut stats) = LAST_STATS.lock() {
        if stats.as_deref() == Some(text.as_str()) {
            return;
        }
        *stats = Some(text);
    }
    if TRAY_READY.load(Ordering::SeqCst) {
        update_tooltip(app, "Connected");
    }
}

fn update_tooltip(app: &AppHandle, label: &str) {
    let stats = LAST_STATS
        .lock()
        .ok()
        .and_then(|value| value.clone())
        .filter(|_| label == "Connected");
    let tooltip = match stats {
        Some(stats) => format!("Aether - Client: {label} — {stats}"),
        None => format!("Aether - Client: {label}"),
    };
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tooltip));
    }
}

fn format_rate(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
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

/// Takes a queued tray request once. The interface calls this on boot, on focus and after
/// the `quick-action` event, so a request survives either ordering.
pub fn take_quick_action() -> Option<String> {
    PENDING_ACTION
        .lock()
        .ok()
        .and_then(|mut guard| guard.take())
}

fn queue_action(app: &AppHandle, action: &str) {
    if let Ok(mut guard) = PENDING_ACTION.lock() {
        *guard = Some(action.to_string());
    }
    let _ = app.emit("quick-action", serde_json::json!({ "action": action }));
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        OPEN_ID => show_main(app),
        TOGGLE_ID => {
            let phase = crate::tunnel::status(app).phase;
            if toggle_is_disconnect(&phase) {
                if let Err(error) = crate::tunnel::stop(app) {
                    crate::diagnostics::note(format!("tray: could not stop the tunnel: {error}"));
                }
            } else {
                // The settings live in the interface; bring it forward and let it own the
                // start, the same way the Android tile does.
                show_main(app);
                queue_action(app, "connect");
            }
        }
        QUIT_ID => {
            // Take the routes and the engine down before exiting so Quit never leaves the
            // machine routed through a tunnel whose interface is gone.
            crate::tun::stop_quiet(app);
            crate::tunnel::shutdown(app);
            app.exit(0);
        }
        _ => {}
    }
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Closing the window while a tunnel is active hides it to the tray instead, so the tunnel
/// keeps running like it does on Android when the task is dismissed. Returns true when the
/// close was turned into a hide.
pub fn keep_running_on_close(app: &AppHandle) -> bool {
    if !TRAY_READY.load(Ordering::SeqCst) {
        return false;
    }
    let phase = crate::tunnel::status(app).phase;
    let active =
        matches!(phase.as_str(), "starting" | "connected") || crate::tun::status(app).active;
    if !active {
        return false;
    }
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    if let Err(error) = window.hide() {
        crate::diagnostics::note(format!("window: could not hide to the tray: {error}"));
        return false;
    }
    crate::diagnostics::note("window: hidden; the tunnel keeps running in the tray");
    true
}

fn status_label(phase: &str) -> &'static str {
    match phase {
        "starting" => "Connecting",
        "connected" => "Connected",
        "stopping" => "Stopping",
        "error" => "Error",
        _ => "Idle",
    }
}

fn toggle_is_disconnect(phase: &str) -> bool {
    matches!(phase, "starting" | "connected" | "stopping")
}

fn toggle_label(phase: &str) -> &'static str {
    if toggle_is_disconnect(phase) {
        "Disconnect"
    } else {
        "Connect"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_menu_follows_the_tunnel_phase() {
        assert_eq!(status_label("stopped"), "Idle");
        assert_eq!(status_label("starting"), "Connecting");
        assert_eq!(status_label("connected"), "Connected");
        assert_eq!(status_label("stopping"), "Stopping");
        assert_eq!(status_label("error"), "Error");

        assert_eq!(toggle_label("stopped"), "Connect");
        assert_eq!(toggle_label("error"), "Connect");
        assert_eq!(toggle_label("starting"), "Disconnect");
        assert_eq!(toggle_label("connected"), "Disconnect");
        assert_eq!(toggle_label("stopping"), "Disconnect");
    }
}
