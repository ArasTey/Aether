//! Applies a pasted `aether ...` command to the interface's settings.
//!
//! The engine owns the real parser (`aether/src/cli.rs`). This module mirrors the flags
//! the interface exposes, so a command and the form agree on every option. The field
//! registry is still the single source of truth: a flag reaches a control by the same id,
//! and the environment the engine receives is built from that control afterwards. A command
//! begins from the registry defaults, so the form lands where a fresh engine run would.

use serde::Serialize;

use crate::fields::{Kind, Settings, FIELDS};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    /// The whole configuration the command describes: the registry defaults with its flags
    /// laid over them, as a fresh engine run would read it. Empty when the command configures
    /// nothing, so an action such as `--register` cannot wipe the form.
    pub values: Settings,
    /// The ids in the order the command first named them.
    pub changed: Vec<String>,
    /// A note for a command that configures nothing, such as help or version.
    pub message: Option<String>,
}

const HELP: &str = "Paste the flags after `aether`. \
--masque, --wg, --gool and --mim choose the carrier; \
--turbo, --balanced, --thorough, --verified and --ironclad choose the scan; \
-4, -6 and --dual choose the address family. \
The command replaces the saved options the way a fresh engine run would, so \
anything it does not name returns to its default. Start the tunnel with Start tunnel.";

pub fn apply(line: &str) -> Result<Applied, String> {
    let mut args = tokenize(line)?;
    if args.is_empty() {
        return Err("Type an Aether command, for example: aether --masque --turbo -4".into());
    }
    if is_program(&args[0]) {
        args.remove(0);
    }
    if args.is_empty() {
        return Ok(Applied {
            values: Settings::new(),
            changed: Vec::new(),
            message: Some(HELP.into()),
        });
    }

    // Every non-secret field starts at its default, including the empty ones, so a command
    // also clears text the person had typed. Secrets are left alone: the engine starts
    // without them on a command line too, but wiping a saved token on a paste would be a
    // surprise, and they cannot change the tunnel unless a command names their feature.
    // Registration is an action the Engine view owns, not a setting, so its picker stays put.
    let mut values: Settings = FIELDS
        .iter()
        .filter(|field| field.kind != Kind::Secret && field.id != "register")
        .map(|field| (field.id.to_string(), field.default.to_string()))
        .collect();
    let mut changed = Vec::new();
    let mut note: Option<String> = None;
    let mut i = 0;

    while i < args.len() {
        let flag = args[i].as_str();

        macro_rules! value {
            () => {{
                i += 1;
                args.get(i)
                    .cloned()
                    .ok_or_else(|| format!("{flag} needs a value."))?
            }};
        }

        match flag {
            "help" | "-h" | "--help" => {
                return Ok(Applied {
                    values: Settings::new(),
                    changed: Vec::new(),
                    message: Some(HELP.into()),
                });
            }
            "-v" | "--version" => {
                return Ok(Applied {
                    values: Settings::new(),
                    changed: Vec::new(),
                    message: Some(format!("Aether - Client {}", env!("CARGO_PKG_VERSION"))),
                });
            }

            "-4" => put(&mut values, &mut changed, "ip", "v4"),
            "-6" => put(&mut values, &mut changed, "ip", "v6"),
            "--dual" => put(&mut values, &mut changed, "ip", "both"),

            "--masque" => put(&mut values, &mut changed, "protocol", "masque"),
            "--wg" | "--wireguard" | "--warp" => put(&mut values, &mut changed, "protocol", "wg"),
            "--gool" | "--wiw" => put(&mut values, &mut changed, "protocol", "gool"),
            "--mim" | "--masque-in-masque" => put(&mut values, &mut changed, "protocol", "mim"),
            "--gool-classic" => put(&mut values, &mut changed, "protocol", "gool-classic"),
            "--gool-peer" => {
                put(&mut values, &mut changed, "protocol", "gool");
                let peer = value!();
                put(&mut values, &mut changed, "gool_peer", &peer);
            }

            "--gool-outer" | "--outer-peer" | "--wiw-outer" => {
                let peer = value!();
                put(&mut values, &mut changed, "protocol", "gool-classic");
                put(&mut values, &mut changed, "wiw_outer", &peer);
                put(&mut values, &mut changed, "wiw_scan", "0");
            }
            "--gool-inner" | "--inner-peer" | "--wiw-inner" => {
                let peer = value!();
                put(&mut values, &mut changed, "protocol", "gool-classic");
                put(&mut values, &mut changed, "wiw_inner", &peer);
                put(&mut values, &mut changed, "wiw_scan", "0");
            }
            "--gool-peers" | "--wiw-peers" => {
                let peers = value!();
                put(&mut values, &mut changed, "protocol", "gool-classic");
                put(&mut values, &mut changed, "wiw_peers", &peers);
                put(&mut values, &mut changed, "wiw_scan", "0");
            }
            "--gool-scan" | "--wiw-scan" => {
                put(&mut values, &mut changed, "protocol", "gool-classic");
                put(&mut values, &mut changed, "wiw_scan", "1");
                put(&mut values, &mut changed, "wiw_peers", "");
            }

            "--mim-outer" => {
                let peer = value!();
                put(&mut values, &mut changed, "protocol", "mim");
                put(&mut values, &mut changed, "mim_outer", &peer);
                put(&mut values, &mut changed, "mim_scan", "0");
            }
            "--mim-inner" => {
                let peer = value!();
                put(&mut values, &mut changed, "protocol", "mim");
                put(&mut values, &mut changed, "mim_inner", &peer);
                put(&mut values, &mut changed, "mim_scan", "0");
            }
            "--mim-peers" => {
                let peers = value!();
                put(&mut values, &mut changed, "protocol", "mim");
                put(&mut values, &mut changed, "mim_peers", &peers);
                put(&mut values, &mut changed, "mim_scan", "0");
            }
            "--mim-scan" => {
                put(&mut values, &mut changed, "protocol", "mim");
                put(&mut values, &mut changed, "mim_scan", "1");
                put(&mut values, &mut changed, "mim_peers", "");
            }

            "--turbo" => put(&mut values, &mut changed, "scan", "turbo"),
            "--balanced" => put(&mut values, &mut changed, "scan", "balanced"),
            "--thorough" => put(&mut values, &mut changed, "scan", "thorough"),
            "--verified" | "--stealth" => put(&mut values, &mut changed, "scan", "verified"),
            "--ironclad" => put(&mut values, &mut changed, "scan", "ironclad"),

            "--h2" | "--http2" => put(&mut values, &mut changed, "transport", "h2"),
            "--h3" | "--quic" => put(&mut values, &mut changed, "transport", "h3"),

            "--tor" => put(&mut values, &mut changed, "tor", "inside"),
            "--tor-reverse" => put(&mut values, &mut changed, "tor", "reverse"),
            "--tor-only" => put(&mut values, &mut changed, "tor", "only"),
            "--tor-bridges" => put(&mut values, &mut changed, "tor_bridges", "on"),
            "--no-tor-bridges" => put(&mut values, &mut changed, "tor_bridges", "off"),
            "--tor-bridge" => {
                let bridge = value!();
                append(&mut values, &mut changed, "tor_bridge", &bridge);
            }
            "--tor-pt" => {
                let transport = value!();
                append(&mut values, &mut changed, "tor_pt", &transport);
            }
            "--tor-pt-dir" => {
                let dir = value!();
                append(&mut values, &mut changed, "tor_pt_dir", &dir);
            }

            "--psiphon" => put(&mut values, &mut changed, "psiphon", "inside"),
            "--psiphon-reverse" => put(&mut values, &mut changed, "psiphon", "reverse"),
            "--psiphon-only" => put(&mut values, &mut changed, "psiphon", "only"),

            "--quick-reconnect" => put(&mut values, &mut changed, "quick_reconnect", "on"),
            "--no-quick-reconnect" => put(&mut values, &mut changed, "quick_reconnect", "off"),
            "--verbose" => put(&mut values, &mut changed, "log_level", "debug"),

            "--organization" => {
                let team = value!();
                put(&mut values, &mut changed, "team", &team);
            }

            // Registration is an action, not a tunnel option. Saving it would make the
            // next Start register and exit, so it is reported instead of stored.
            "--register" => {
                let which = value!();
                match which.as_str() {
                    "masque" | "wg" | "gool" | "gool-classic" | "mim" | "all" => {}
                    other => {
                        return Err(format!(
                            "--register takes masque, wg, gool, gool-classic, mim or all, \
                             not '{other}'."
                        ))
                    }
                }
                note = Some(format!(
                    "Registration ('{which}') is an action, not a setting, so it is left out \
                     of the saved options."
                ));
            }

            other => {
                let Some(field) = FIELDS.iter().find(|field| field.flag == other) else {
                    return Err(format!(
                        "The engine has no option '{other}'. Run 'aether --help' on a \
                         command line for the whole list."
                    ));
                };

                match field.kind {
                    Kind::Toggle => put(&mut values, &mut changed, field.id, "1"),
                    Kind::Select => {
                        let pick = value!();
                        if !field.options.contains(&pick.as_str()) {
                            return Err(format!(
                                "{} does not accept '{pick}'. Choose one of: {}.",
                                field.label,
                                field.options.join(", ")
                            ));
                        }
                        put(&mut values, &mut changed, field.id, &pick);
                    }
                    Kind::Number => {
                        let number = value!();
                        if number.is_empty() || !number.chars().all(|ch| ch.is_ascii_digit()) {
                            return Err(format!("{} needs a whole number.", field.label));
                        }
                        put(&mut values, &mut changed, field.id, &number);
                    }
                    Kind::Text | Kind::Secret => {
                        let text = value!();
                        put(&mut values, &mut changed, field.id, &text);
                    }
                }
            }
        }

        i += 1;
    }

    if changed.is_empty() && note.is_none() {
        return Err("That command changed nothing. Add an option, for example --turbo.".into());
    }

    Ok(Applied {
        values: if changed.is_empty() {
            Settings::new()
        } else {
            values
        },
        changed,
        message: note,
    })
}

fn put(values: &mut Settings, changed: &mut Vec<String>, id: &str, value: &str) {
    values.insert(id.to_string(), value.to_string());
    mark(changed, id);
}

/// Repeating a flag that the engine joins with a semicolon appends instead of replacing:
/// `--tor-bridge a --tor-bridge b` is one list, not the last bridge alone.
fn append(values: &mut Settings, changed: &mut Vec<String>, id: &str, value: &str) {
    let joined = match values.get(id) {
        Some(existing) if !existing.trim().is_empty() => {
            format!("{};{}", existing.trim(), value)
        }
        _ => value.to_string(),
    };
    values.insert(id.to_string(), joined);
    mark(changed, id);
}

fn mark(changed: &mut Vec<String>, id: &str) {
    if !changed.iter().any(|seen| seen == id) {
        changed.push(id.to_string());
    }
}

/// A pasted shell line usually starts with the program itself; accept a bare `aether`, a
/// path, and the Windows name so the same line works on every machine.
fn is_program(token: &str) -> bool {
    let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    matches!(name, "aether" | "aether.exe")
}

/// A small shell-like splitter: whitespace separates, quotes keep spaces together, and a
/// backslash escapes the next character outside single quotes.
fn tokenize(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            started = true;
            escaped = false;
            continue;
        }

        match quote {
            Some(open) => {
                if ch == open {
                    quote = None;
                } else if ch == '\\' && open == '"' {
                    escaped = true;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    started = true;
                } else if ch == '\\' {
                    escaped = true;
                    started = true;
                } else if ch.is_whitespace() {
                    if started || !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                        started = false;
                    }
                } else {
                    current.push(ch);
                    started = true;
                }
            }
        }
    }

    if let Some(open) = quote {
        return Err(format!("A {open} quote is left open in the command."));
    }
    if escaped {
        current.push('\\');
    }
    if started || !current.is_empty() {
        tokens.push(current);
    }

    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(id: &str, line: &str) -> String {
        let applied = apply(line).unwrap();
        applied.values.get(id).cloned().unwrap_or_default()
    }

    #[test]
    fn a_pasted_line_sets_the_same_options_as_the_form() {
        let applied = apply("aether --masque --turbo -4").unwrap();
        assert_eq!(
            applied.values.get("protocol").map(String::as_str),
            Some("masque")
        );
        assert_eq!(
            applied.values.get("scan").map(String::as_str),
            Some("turbo")
        );
        assert_eq!(applied.values.get("ip").map(String::as_str), Some("v4"));
        assert!(applied.message.is_none());
    }

    #[test]
    fn aliases_select_the_same_place_as_the_canonical_flag() {
        assert_eq!(env("protocol", "aether --warp"), "wg");
        assert_eq!(env("scan", "aether --stealth"), "verified");
        assert_eq!(env("transport", "aether --http2"), "h2");
        assert_eq!(env("quick_reconnect", "aether --no-quick-reconnect"), "off");
    }

    #[test]
    fn naming_a_nested_hop_selects_that_mode() {
        assert_eq!(
            env("protocol", "aether --wiw-outer 1.2.3.4:2408"),
            "gool-classic"
        );
        assert_eq!(env("protocol", "aether --mim-inner 1.2.3.4:443"), "mim");
        assert_eq!(
            env("gool_peer", "aether --gool-peer 1.2.3.4:2408"),
            "1.2.3.4:2408"
        );
    }

    #[test]
    fn quoted_values_survive_as_one_token() {
        assert_eq!(
            env(
                "tor_bridge",
                "aether --tor-bridge \"obfs4 1.2.3.4:443 cert=abc\""
            ),
            "obfs4 1.2.3.4:443 cert=abc"
        );
    }

    #[test]
    fn repeated_bridges_are_one_list() {
        assert_eq!(
            env("tor_bridge", "aether --tor-bridge one --tor-bridge two"),
            "one;two"
        );
    }

    #[test]
    fn a_choice_outside_the_registry_is_reported() {
        let error = apply("aether --scan warp-speed").unwrap_err();
        assert!(error.contains("Scan depth"));
        assert!(error.contains("ironclad"));
    }

    #[test]
    fn an_unknown_flag_names_itself() {
        let error = apply("aether --fast-and-loose").unwrap_err();
        assert!(error.contains("--fast-and-loose"));
    }

    #[test]
    fn help_and_version_only_report() {
        assert!(apply("aether --help").unwrap().message.is_some());
        assert!(apply("aether -v").unwrap().message.is_some());
    }

    #[test]
    fn an_unbalanced_quote_is_reported() {
        assert!(apply("aether --tor-bridge \"open").is_err());
    }

    #[test]
    fn a_command_resets_what_it_does_not_name() {
        // The CLI starts from its defaults on every run. A paste must do the same, or a
        // previous `--psiphon-only` would quietly keep MASQUE from ever running.
        let applied = apply("aether --masque --turbo").unwrap();
        assert_eq!(
            applied.values.get("psiphon").map(String::as_str),
            Some("off")
        );
        assert_eq!(applied.values.get("tor").map(String::as_str), Some("off"));
        // Empty defaults are part of the reset too: a team typed into the form goes away,
        // exactly as it would on a command line that does not name it.
        assert_eq!(applied.values.get("team").map(String::as_str), Some(""));
        // Saved credentials are the one exception, so a paste cannot destroy them.
        assert!(!applied.values.contains_key("access_token"));
        assert_eq!(
            applied.values.get("protocol").map(String::as_str),
            Some("masque")
        );
        assert_eq!(applied.changed, vec!["protocol", "scan"]);
    }

    #[test]
    fn registration_is_reported_rather_than_saved_as_an_option() {
        let applied = apply("aether --masque --register all").unwrap();
        assert_eq!(
            applied.values.get("protocol").map(String::as_str),
            Some("masque")
        );
        // The dropdown is an action, not a tunnel option, so the command leaves it alone.
        assert!(!applied.values.contains_key("register"));
        assert!(!applied.changed.iter().any(|id| id == "register"));
        assert!(applied.message.unwrap().contains("Registration"));

        let only = apply("aether --register wg").unwrap();
        assert!(only.values.is_empty());
        assert!(only.message.is_some());
    }

    #[test]
    fn the_engine_environment_carries_what_the_command_named() {
        let mut settings = crate::fields::defaults();
        settings.extend(apply("aether --wg --h2 --scan ironclad").unwrap().values);
        let vars = crate::fields::env_vars(&settings).unwrap();
        let get = |name: &str| {
            vars.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };

        assert_eq!(get("AETHER_PROTOCOL"), Some("wg"));
        assert_eq!(get("AETHER_SCAN"), Some("ironclad"));
        // WireGuard has no MASQUE transport, so the transport field is left out.
        assert_eq!(get("AETHER_MASQUE_HTTP2"), None);
    }

    #[test]
    fn chain_placements_reach_the_engine() {
        let mut settings = crate::fields::defaults();
        settings.extend(apply("aether --tor-reverse --tor-bridges").unwrap().values);
        let vars = crate::fields::env_vars(&settings).unwrap();
        let get = |name: &str| {
            vars.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };

        assert_eq!(get("AETHER_TOR"), Some("reverse"));
        assert_eq!(get("AETHER_TOR_BRIDGES"), Some("auto"));
    }
}
