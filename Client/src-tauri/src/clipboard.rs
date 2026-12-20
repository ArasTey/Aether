//! Writes text to the system clipboard on desktop platforms.
//!
//! The WebView clipboard is gesture-gated and can be refused in a bundled shell, so the
//! interface calls the backend first. Each platform gets its native path: the Win32
//! clipboard API on Windows (Unicode safe and no helper process), `pbcopy` on macOS, and
//! the usual Wayland/X11 tools on Linux. A clipboard helper is always started with null
//! output streams and a bounded wait, and is reaped if its input pipe breaks or it hangs.

use std::time::Duration;

/// A clipboard helper that never returns must not hold the interface thread forever.
const CLIPBOARD_WAIT: Duration = Duration::from_secs(3);

/// The command candidates for a Linux session, in preference order. Wayland sessions pick
/// `wl-copy` first; X11 sessions do not spend a failed spawn on it before trying X tools.
/// Every session still falls back to the other family, because both can be available.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn linux_clipboard_order(wayland: bool) -> [(&'static str, &'static [&'static str]); 3] {
    const NO_ARGS: &[&str] = &[];
    const XCLIP_ARGS: &[&str] = &["-selection", "clipboard"];
    const XSEL_ARGS: &[&str] = &["--clipboard", "--input"];
    if wayland {
        [
            ("wl-copy", NO_ARGS),
            ("xclip", XCLIP_ARGS),
            ("xsel", XSEL_ARGS),
        ]
    } else {
        [
            ("xclip", XCLIP_ARGS),
            ("xsel", XSEL_ARGS),
            ("wl-copy", NO_ARGS),
        ]
    }
}

pub fn copy(text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        copy_windows(text)
    }
    #[cfg(target_os = "macos")]
    {
        copy_command("pbcopy", &[], text)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        copy_linux(text)
    }
}

#[cfg(target_os = "macos")]
fn copy_command(program: &str, args: &[&str], text: &str) -> Result<(), String> {
    write_via_command(program, args, text)
        .map_err(|error| format!("The clipboard is not available: {error}"))
}

#[cfg(unix)]
fn write_via_command(program: &str, args: &[&str], text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // On Windows the desktop build has no console; on Unix this is a no-op.
    crate::no_console(&mut command);

    let mut child = command
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;

    let mut stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{program}: standard input was not connected"));
        }
    };
    if let Err(error) = stdin.write_all(text.as_bytes()) {
        // A tool that exited early leaves a broken pipe; reap it instead of leaving a
        // zombie or a child behind.
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{program}: {error}"));
    }
    // Closing the pipe is the EOF clipboard tools wait for before taking ownership.
    drop(stdin);

    let deadline = Instant::now() + CLIPBOARD_WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("{program} exited with {status}")),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{program} did not finish"));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program}: {error}"));
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn copy_linux(text: &str) -> Result<(), String> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY")
        .map(|value| !value.is_empty())
        .unwrap_or(false);
    let mut last = String::from("no clipboard command is installed");

    for (program, args) in linux_clipboard_order(wayland) {
        match write_via_command(program, args, text) {
            Ok(()) => return Ok(()),
            Err(error) => last = error,
        }
    }
    Err(format!("The clipboard is not available: {last}"))
}

#[cfg(windows)]
fn copy_windows(text: &str) -> Result<(), String> {
    use std::ffi::c_void;
    use std::ptr;
    use std::thread::sleep;
    use std::time::Duration;

    type Bool = i32;
    type Handle = *mut c_void;
    type Hglobal = *mut c_void;
    type Uint = u32;
    type SizeT = usize;

    const CF_UNICODETEXT: Uint = 13;
    const GMEM_MOVEABLE: Uint = 0x0002;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(owner: Handle) -> Bool;
        fn EmptyClipboard() -> Bool;
        fn SetClipboardData(format: Uint, memory: Handle) -> Handle;
        fn CloseClipboard() -> Bool;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: Uint, bytes: SizeT) -> Hglobal;
        fn GlobalLock(memory: Hglobal) -> *mut c_void;
        fn GlobalUnlock(memory: Hglobal) -> Bool;
        fn GlobalFree(memory: Hglobal) -> Hglobal;
    }

    // CF_UNICODETEXT is a NUL-terminated UTF-16 buffer; `clip` would round-trip through
    // the console code page and corrupt non-ASCII log lines.
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let bytes = wide.len() * std::mem::size_of::<u16>();
    let mut last = String::from("the clipboard was busy");

    // Another process can hold the clipboard briefly; retry the open before giving up.
    for _ in 0..10 {
        if unsafe { OpenClipboard(ptr::null_mut()) } == 0 {
            last = "another app is holding the clipboard".to_string();
            sleep(Duration::from_millis(25));
            continue;
        }

        let result = unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if memory.is_null() {
                Err("could not allocate clipboard memory".to_string())
            } else {
                let target = GlobalLock(memory) as *mut u16;
                if target.is_null() {
                    GlobalFree(memory);
                    Err("could not lock clipboard memory".to_string())
                } else {
                    ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
                    GlobalUnlock(memory);
                    if EmptyClipboard() == 0 {
                        GlobalFree(memory);
                        Err("could not clear the clipboard".to_string())
                    } else if SetClipboardData(CF_UNICODETEXT, memory).is_null() {
                        // SetClipboardData only takes ownership on success.
                        GlobalFree(memory);
                        Err("the clipboard refused the text".to_string())
                    } else {
                        Ok(())
                    }
                }
            }
        };
        unsafe {
            CloseClipboard();
        }

        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                last = error;
                sleep(Duration::from_millis(25));
            }
        }
    }

    Err(format!("The clipboard is not available: {last}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_clipboard_follows_the_session() {
        let wayland = linux_clipboard_order(true);
        assert_eq!(wayland[0].0, "wl-copy");
        assert_eq!(wayland[1].0, "xclip");
        assert_eq!(wayland[2].0, "xsel");

        let x11 = linux_clipboard_order(false);
        assert_eq!(x11[0].0, "xclip");
        assert_eq!(x11[1].0, "xsel");
        assert_eq!(x11[2].0, "wl-copy");
        assert_eq!(x11[0].1, &["-selection", "clipboard"][..]);
        assert_eq!(x11[1].1, &["--clipboard", "--input"][..]);
        assert!(wayland[0].1.is_empty());
    }
}
