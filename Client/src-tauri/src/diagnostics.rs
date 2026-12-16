//! Where a run explains itself when nobody is watching.
//!
//! A bundled build on Windows has no console, so a panic takes the window with it and leaves
//! no message at all, and a crash in the middle of the stop path leaves nothing to read. One
//! file in the app data folder carries the run: it is replaced at start, the stop path writes
//! its steps as they happen, and a panic keeps its message and backtrace. The next start
//! begins a fresh file, so the last line of an old one belongs to the run that ended badly.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::Manager;

static LOG: OnceLock<PathBuf> = OnceLock::new();

/// Open the file and take over panics. Called once, before the first window is shown.
pub fn install(app: &tauri::App) {
    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("client.log");
    let _ = LOG.set(path.clone());

    let started = format!(
        "Aether - Client {} on {} {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = fs::write(&path, started);

    std::panic::set_hook(Box::new(move |info| {
        let mut report = format!("[{}] panic: {info}\n", stamp());
        report.push_str(&std::backtrace::Backtrace::force_capture().to_string());
        report.push('\n');
        append(&report);
        // Keep the usual stderr line for a development build.
        eprintln!("{report}");
    }));
}

/// One line about what the app is doing, in the order it happened.
pub fn note(message: impl AsRef<str>) {
    append(&format!("[{}] {}\n", stamp(), message.as_ref()));
}

fn append(text: &str) {
    let Some(path) = LOG.get() else {
        return;
    };
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = file.write_all(text.as_bytes());
}

fn stamp() -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}.{:03}", elapsed.as_secs(), elapsed.subsec_millis())
}
