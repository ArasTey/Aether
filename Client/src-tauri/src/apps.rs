//! Per-app routing: the desktop counterpart of Android's split-tunnel picker.
//!
//! Android hands package names to `VpnService.Builder`; on the desktop the system route is
//! carried by the sing-box bridge, whose route and DNS rules can match process names. This
//! module lists the apps a person can choose from on each desktop platform and validates
//! the choice before the bridge configuration is written.

use std::collections::HashSet;

use crate::VpnRouting;

#[cfg(not(target_os = "android"))]
use std::path::PathBuf;

#[cfg(not(target_os = "android"))]
use crate::InstalledApp;

pub const ROUTING_ALL: &str = "all";
pub const ROUTING_ONLY: &str = "only";
pub const ROUTING_EXCEPT: &str = "except";

/// A validated split-tunnel choice. `apps` holds process names on desktop and package
/// names on Android.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitRouting {
    pub mode: String,
    pub apps: Vec<String>,
}

impl SplitRouting {
    #[allow(dead_code)]
    pub fn all() -> Self {
        Self {
            mode: ROUTING_ALL.to_string(),
            apps: Vec::new(),
        }
    }
}

/// Validates the per-app choice before a tunnel or bridge is started. Stale or malformed
/// entries are dropped; `only` with no usable selection is refused so it can never
/// silently route nothing.
pub fn normalize_routing(routing: &VpnRouting) -> Result<SplitRouting, String> {
    let mode = match routing.mode.trim().to_ascii_lowercase().as_str() {
        "" | "all" => ROUTING_ALL,
        "only" => ROUTING_ONLY,
        "except" => ROUTING_EXCEPT,
        other => {
            return Err(format!(
                "Unknown app routing mode '{other}'. Choose all, only or except."
            ))
        }
    };

    let mut apps: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for raw in &routing.packages {
        let app = raw.trim();
        if app.is_empty() || app.len() > 128 {
            continue;
        }
        #[cfg(target_os = "android")]
        let valid = app
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_');
        #[cfg(not(target_os = "android"))]
        let valid = !app
            .chars()
            .any(|ch| ch.is_control() || ch == '/' || ch == '\\');
        if !valid {
            continue;
        }
        if seen.insert(package_key(app)) {
            apps.push(app.to_string());
        }
    }

    if mode == ROUTING_ONLY && apps.is_empty() {
        return Err(
            "Choose at least one app when only selected apps should use the tunnel.".into(),
        );
    }

    Ok(SplitRouting {
        mode: mode.to_string(),
        apps,
    })
}

fn package_key(name: &str) -> String {
    #[cfg(windows)]
    {
        name.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        name.to_string()
    }
}

/// Expands the chosen app identifiers into the process names sing-box should match.
/// Android uses package names directly. On macOS a bundle's network traffic can come from
/// nested helper executables, so the selected bundle's helpers join its main executable.
pub fn route_process_names(apps: &[String]) -> Vec<String> {
    #[cfg(target_os = "android")]
    {
        apps.to_vec()
    }
    #[cfg(not(target_os = "android"))]
    {
        route_process_names_desktop(apps)
    }
}

#[cfg(not(target_os = "android"))]
fn is_self_app(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "aether"
            | "aether.exe"
            | "aether-client"
            | "aether-client.exe"
            | "aether - client"
            | "aether - client.exe"
    )
}

#[cfg(not(target_os = "android"))]
fn finish_apps(mut apps: Vec<InstalledApp>) -> Vec<InstalledApp> {
    apps.retain(|app| {
        let label = app.label.trim();
        let package = app.package.trim();
        !label.is_empty() && !package.is_empty() && !is_self_app(package)
    });
    apps.sort_by(|left, right| {
        left.label
            .to_lowercase()
            .cmp(&right.label.to_lowercase())
            .then_with(|| left.package.cmp(&right.package))
    });
    let mut seen = HashSet::new();
    apps.into_iter()
        .filter(|app| seen.insert(package_key(app.package.trim())))
        .map(|app| InstalledApp {
            package: app.package.trim().to_string(),
            label: app.label.trim().to_string(),
        })
        .collect()
}

#[cfg(not(target_os = "android"))]
pub fn list_installed() -> Result<Vec<InstalledApp>, String> {
    #[cfg(target_os = "macos")]
    {
        list_macos()
    }
    #[cfg(windows)]
    {
        list_windows()
    }
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
    {
        list_linux()
    }
}

// ---------------------------------------------------------------- desktop expansion

#[cfg(not(target_os = "android"))]
fn route_process_names_desktop(apps: &[String]) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        let selected: HashSet<&str> = apps.iter().map(String::as_str).collect();
        let mut result = apps.to_vec();
        let mut seen: HashSet<String> = apps.iter().map(|name| package_key(name)).collect();
        if let Ok(details) = macos_bundles() {
            for (bundle, app) in details {
                if !selected.contains(app.package.as_str()) {
                    continue;
                }
                for helper in macos_helpers(&bundle) {
                    if seen.insert(package_key(&helper)) {
                        result.push(helper);
                    }
                }
            }
        }
        result
    }
    #[cfg(not(target_os = "macos"))]
    {
        apps.to_vec()
    }
}

// ---------------------------------------------------------------- macOS

#[cfg(target_os = "macos")]
fn list_macos() -> Result<Vec<InstalledApp>, String> {
    let details = macos_bundles()?;
    Ok(finish_apps(
        details.into_iter().map(|(_, app)| app).collect(),
    ))
}

/// One record per application bundle, with the bundle kept beside the process name so
/// split routing can also find the helpers nested inside it.
#[cfg(target_os = "macos")]
fn macos_bundles() -> Result<Vec<(PathBuf, InstalledApp)>, String> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }

    let mut bundles = Vec::new();
    for root in roots {
        find_bundles(&root, 0, &mut bundles);
    }

    let mut apps = Vec::new();
    for bundle in bundles {
        let Some(label) = bundle
            .file_stem()
            .and_then(|name| name.to_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let package = macos_executable(&bundle).unwrap_or_else(|| label.clone());
        if is_self_app(&package) {
            continue;
        }
        apps.push((bundle, InstalledApp { package, label }));
    }
    Ok(apps)
}

#[cfg(target_os = "macos")]
fn find_bundles(dir: &std::path::Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let is_bundle = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if is_bundle {
            found.push(path);
        } else if depth < 2 {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with('.') {
                find_bundles(&path, depth + 1, found);
            }
        }
    }
}

/// Finds the executable names of helper apps and XPC services nested inside a bundle.
/// Chromium's network service runs in a helper process, so matching only the main bundle
/// executable would miss the connections it makes.
#[cfg(target_os = "macos")]
fn macos_helpers(bundle: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let Some(root) = bundle.file_stem().and_then(|name| name.to_str()) else {
        return found;
    };
    collect_macos_helpers(&bundle.join("Contents"), 0, &mut found, &mut seen);
    found.retain(|name| name != root);
    found
}

#[cfg(target_os = "macos")]
fn collect_macos_helpers(
    dir: &std::path::Path,
    depth: usize,
    found: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let is_app = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        let is_xpc = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("xpc"));
        if is_app || is_xpc {
            if let Some(executable) = macos_executable(&path).or_else(|| macos_macos_binary(&path))
            {
                if seen.insert(executable.clone()) {
                    found.push(executable);
                }
            }
            // A helper bundle can hold its own nested helpers.
            if is_app {
                collect_macos_helpers(&path.join("Contents"), depth + 1, found, seen);
            }
            continue;
        }
        // `Contents/Helpers` and `Contents/MacOS` can contain loose executables too.
        if name == "Helpers" {
            collect_loose_macos_executables(&path, found, seen);
        }
        collect_macos_helpers(&path, depth + 1, found, seen);
    }
}

#[cfg(target_os = "macos")]
fn collect_loose_macos_executables(
    dir: &std::path::Path,
    found: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_executable = std::fs::metadata(&path)
            .map(|meta| meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false);
        if !is_executable {
            continue;
        }
        if let Some(name) = entry.file_name().to_str().map(str::to_string) {
            if seen.insert(name.clone()) {
                found.push(name);
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_macos_binary(bundle: &std::path::Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = bundle.join("Contents").join("MacOS");
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_file()
            && std::fs::metadata(&path)
                .map(|meta| meta.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        {
            if let Some(name) = entry.file_name().to_str() {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// `Info.plist` names the real executable. Most bundles match their folder name, but
/// Electron apps and a few system apps do not, and a mismatch would make the app rule
/// silently miss them. `plutil` reads both XML and binary plists.
#[cfg(target_os = "macos")]
fn macos_executable(bundle: &std::path::Path) -> Option<String> {
    use std::process::{Command, Stdio};

    let plist = bundle.join("Contents").join("Info.plist");
    if !plist.is_file() {
        return None;
    }
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleExecutable", "raw", "-o", "-"])
        .arg(&plist)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() || value.contains('/') || value.contains('\\') {
        None
    } else {
        Some(value)
    }
}

// ---------------------------------------------------------------- Windows

#[cfg(windows)]
fn list_windows() -> Result<Vec<InstalledApp>, String> {
    use std::process::{Command, Stdio};

    // Start Menu shortcuts cover the apps people launch, including Store apps that expose a
    // desktop shortcut. The executable basename is exactly what sing-box's process_name
    // rule compares against.
    let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$shell = New-Object -ComObject WScript.Shell
$items = New-Object System.Collections.ArrayList
$roots = @(
  (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs'),
  (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs')
)
foreach ($root in $roots) {
  if (Test-Path -LiteralPath $root) {
    Get-ChildItem -LiteralPath $root -Recurse -Filter '*.lnk' | ForEach-Object {
      $target = $shell.CreateShortcut($_.FullName).TargetPath
      if ($target -and $target.ToLowerInvariant().EndsWith('.exe')) {
        [void]$items.Add([pscustomobject]@{
          label = $_.BaseName
          package = [System.IO.Path]::GetFileName($target)
        })
      }
    }
  }
}
ConvertTo-Json -InputObject @($items) -Compress
"#;
    let mut command = Command::new("powershell");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let _ = crate::no_console(&mut command);
    let output = command
        .output()
        .map_err(|error| format!("Could not list installed apps: {error}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if message.is_empty() {
            "Windows did not return the installed app list.".to_string()
        } else {
            format!("Could not list installed apps: {message}")
        });
    }
    parse_windows_apps(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(any(windows, test))]
fn parse_windows_apps(raw: &str) -> Result<Vec<InstalledApp>, String> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let value: serde_json::Value = serde_json::from_str(trimmed)
        .map_err(|error| format!("Windows returned an unreadable app list: {error}"))?;
    let items: Vec<&serde_json::Value> = match &value {
        serde_json::Value::Array(items) => items.iter().collect(),
        serde_json::Value::Object(_) => vec![&value],
        _ => Vec::new(),
    };
    let mut apps = Vec::new();
    for item in items {
        let label = item["label"].as_str().unwrap_or("").trim();
        let package = item["package"].as_str().unwrap_or("").trim();
        if label.is_empty() || package.is_empty() {
            continue;
        }
        apps.push(InstalledApp {
            package: package.to_string(),
            label: label.to_string(),
        });
    }
    Ok(finish_apps(apps))
}

// ---------------------------------------------------------------- Linux

#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
fn list_linux() -> Result<Vec<InstalledApp>, String> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(&home).join(".local/share/applications"));
    }
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data_home).join("applications"));
    }
    if let Some(dirs) = std::env::var_os("XDG_DATA_DIRS") {
        for dir in std::env::split_paths(&dirs) {
            roots.push(dir.join("applications"));
        }
    } else {
        roots.push(PathBuf::from("/usr/local/share/applications"));
        roots.push(PathBuf::from("/usr/share/applications"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".local/share/flatpak/exports/share/applications"));
    }
    roots.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    roots.push(PathBuf::from("/var/lib/snapd/desktop/applications"));

    let mut files = Vec::new();
    for root in roots {
        find_desktop_files(&root, 0, &mut files);
    }

    let mut apps = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Some((package, label)) = desktop_entry(&text) else {
            continue;
        };
        apps.push(InstalledApp { package, label });
    }
    Ok(finish_apps(apps))
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
fn find_desktop_files(dir: &std::path::Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            find_desktop_files(&path, depth + 1, found);
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
        {
            found.push(path);
        }
    }
}

#[cfg(any(all(unix, not(any(target_os = "macos", target_os = "android"))), test))]
fn desktop_entry(content: &str) -> Option<(String, String)> {
    let mut in_desktop = false;
    let mut seen_section = false;
    let mut name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut kind: Option<String> = None;
    let mut hidden = false;
    let mut no_display = false;

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if seen_section {
                break;
            }
            seen_section = true;
            in_desktop = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" if name.is_none() && !value.is_empty() => name = Some(value.to_string()),
            "Exec" if exec.is_none() && !value.is_empty() => exec = Some(value.to_string()),
            "Type" => kind = Some(value.to_string()),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if hidden || no_display || kind.as_deref() != Some("Application") {
        return None;
    }
    let label = name?;
    let package = desktop_program(&exec?)?;
    Some((package, label))
}

#[cfg(any(all(unix, not(any(target_os = "macos", target_os = "android"))), test))]
fn desktop_program(exec: &str) -> Option<String> {
    let tokens = split_exec(exec);
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        let name = token.rsplit('/').next().unwrap_or(token);
        if name == "env" {
            index += 1;
            // `env [-u NAME] VAR=value command` skips env's options and assignments.
            while index < tokens.len() {
                let arg = tokens[index].as_str();
                if matches!(arg, "-u" | "--unset" | "-C" | "--chdir") {
                    index = (index + 2).min(tokens.len());
                    continue;
                }
                if arg.starts_with('-') || (arg.contains('=') && !arg.contains('/')) {
                    index += 1;
                    continue;
                }
                break;
            }
            break;
        }
        if token.starts_with('-') {
            index += 1;
            continue;
        }
        if token.contains('=') && !token.contains('/') {
            index += 1;
            continue;
        }
        break;
    }
    let command = tokens.get(index)?;
    let base = command.rsplit('/').next().unwrap_or(command).trim();
    if base.is_empty() {
        return None;
    }
    if base == "flatpak" {
        // `flatpak run [options] org.example.App` runs the app inside a sandbox. `--command`
        // names the real executable when it differs from the app id's last component.
        let mut after_run = false;
        let mut command_override: Option<String> = None;
        let mut after: Vec<&str> = Vec::new();
        let mut iter = tokens[index + 1..].iter();
        while let Some(token) = iter.next() {
            if !after_run {
                if token == "run" {
                    after_run = true;
                }
                continue;
            }
            if token == "--command" {
                command_override = iter.next().cloned();
                continue;
            }
            if let Some(value) = token.strip_prefix("--command=") {
                command_override = Some(value.to_string());
                continue;
            }
            if token.starts_with('-') {
                continue;
            }
            after.push(token);
        }
        if let Some(command) = command_override {
            let bin = command.rsplit('/').next().unwrap_or(&command).trim();
            return (!bin.is_empty()).then(|| bin.to_string());
        }
        let app_id = after.first()?;
        return app_id
            .rsplit('.')
            .next()
            .map(|name| name.to_ascii_lowercase())
            .filter(|name| !name.is_empty());
    }
    Some(base.to_string())
}

#[cfg(any(all(unix, not(any(target_os = "macos", target_os = "android"))), test))]
fn split_exec(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    // Field codes such as %U and %F are desktop-entry placeholders, never arguments.
    tokens.retain(|token| !(token.starts_with('%') && token.len() <= 2));
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routing(mode: &str, apps: &[&str]) -> VpnRouting {
        VpnRouting {
            mode: mode.to_string(),
            packages: apps.iter().map(|app| app.to_string()).collect(),
        }
    }

    #[test]
    fn routing_modes_and_duplicates_are_normalized() {
        let all = normalize_routing(&routing("", &["firefox"])).unwrap();
        assert_eq!(all.mode, "all");
        assert_eq!(all.apps, vec!["firefox"]);

        let only = normalize_routing(&routing(" ONLY ", &["firefox", "firefox", " "])).unwrap();
        assert_eq!(only.mode, "only");
        assert_eq!(only.apps, vec!["firefox"]);

        let except = normalize_routing(&routing("except", &["Google Chrome", "bad/name"])).unwrap();
        assert_eq!(except.mode, "except");
        assert_eq!(except.apps, vec!["Google Chrome"]);

        assert!(normalize_routing(&routing("some", &[])).is_err());
        let error = normalize_routing(&routing("only", &[])).unwrap_err();
        assert!(error.contains("at least one app"));
        let empty = normalize_routing(&routing("only", &["", "../bad"])).unwrap_err();
        assert!(empty.contains("at least one app"));
    }

    #[test]
    fn windows_app_json_accepts_arrays_and_single_objects() {
        let many = parse_windows_apps(
            r#"[{"label":"Firefox","package":"firefox.exe"},{"label":"Aether - Client","package":"aether-client.exe"}]"#,
        )
        .unwrap();
        assert_eq!(
            many,
            vec![InstalledApp {
                package: "firefox.exe".into(),
                label: "Firefox".into()
            }]
        );

        let one = parse_windows_apps(r#"{"label":"Notepad","package":"notepad.exe"}"#).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].package, "notepad.exe");
        assert!(parse_windows_apps("").unwrap().is_empty());
    }

    #[test]
    fn desktop_entries_become_process_names() {
        let entry = "[Desktop Entry]\nType=Application\nName=Firefox\nExec=env MOZ_ENABLE_WAYLAND=1 /usr/lib/firefox/firefox %u\nNoDisplay=false\n";
        assert_eq!(
            desktop_entry(entry),
            Some(("firefox".to_string(), "Firefox".to_string()))
        );

        let quoted = "[Desktop Entry]\nType=Application\nName=Text Editor\nExec=\"/opt/My App/editor\" --new-window %F\n";
        assert_eq!(
            desktop_entry(quoted),
            Some(("editor".to_string(), "Text Editor".to_string()))
        );

        let absolute_env = "[Desktop Entry]\nType=Application\nName=Browser\nExec=/usr/bin/env -u NO_AT_BRIDGE GDK_BACKEND=wayland /usr/lib/firefox/firefox %u\n";
        assert_eq!(
            desktop_entry(absolute_env),
            Some(("firefox".to_string(), "Browser".to_string()))
        );

        let flatpak = "[Desktop Entry]\nType=Application\nName=Example\nExec=/usr/bin/flatpak run --branch=stable org.example.Example\n";
        assert_eq!(
            desktop_entry(flatpak),
            Some(("example".to_string(), "Example".to_string()))
        );
        let flatpak_command = "[Desktop Entry]\nType=Application\nName=Calculator\nExec=/usr/bin/flatpak run --branch=stable --command=gnome-calculator --file-forwarding org.gnome.Calculator @@u %u @@\n";
        assert_eq!(
            desktop_entry(flatpak_command),
            Some(("gnome-calculator".to_string(), "Calculator".to_string()))
        );

        let hidden =
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=hidden\nNoDisplay=true\n";
        assert!(desktop_entry(hidden).is_none());
        let link = "[Desktop Entry]\nType=Link\nName=Site\nURL=https://example.com\n";
        assert!(desktop_entry(link).is_none());
        let other = "[Desktop Entry]\nType=Application\nName=First\nExec=first\n[Desktop Action New]\nName=Ignored\n";
        assert_eq!(
            desktop_entry(other),
            Some(("first".to_string(), "First".to_string()))
        );
    }
}
