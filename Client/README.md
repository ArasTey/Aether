# Aether - Client

A desktop front end for the Aether engine, for people who want the tunnel
without remembering flags. It runs the **official** `aether` binary as a managed
child process and turns its whole option surface into a clickable interface.

The client lives in `Client/` of the Aether repository. It does not bundle or
modify the engine; it downloads a published release or uses a build you point it
at.

![Aether - Client with a live tunnel: connected, counters running, and the engine's own log](docs/connected.png)

## What it does

- Downloads the latest official release once, verifies the SHA-256 GitHub
  publishes, and installs the whole release folder, including the `pt/`
  transports that Psiphon and Lyrebird use.
- Starts a local SOCKS5 proxy and proves it works by sending a real request
  through it.
- Can route the whole system through that proxy with a TUN interface, for apps
  that do not know what a SOCKS5 proxy is, with **Per-app routing** to send only
  selected apps through the tunnel or let selected apps bypass it.
- Runs an **Auto check** tab next to **Connections** that tests all six
  connection methods at once in separate child processes on separate local
  ports and reports the working `aether ...` command.
- Exposes **every option the engine accepts**, including the ones that only
  exist as environment variables.
- Shows the engine's own log lines, live counters, and a state you can read from
  across the room instead of guessing.
- On macOS, Windows and Linux, a tray icon shows the tunnel state and live rates
  with Connect, Disconnect, Open and Quit. Closing the window while the tunnel is
  live hides it to the tray instead of taking the tunnel down; Quit stops it
  cleanly.
- **Copy** uses the native clipboard on macOS, Windows and Linux (Wayland or the
  X11 helper), without opening console windows or freezing the interface.

## Requirements

- Node.js 18+ and npm (development)
- Rust 1.77.2+ with Cargo (development)
- macOS 10.15+, Windows 10+, or a modern Linux desktop
- Network access to `github.com` on first run, or a binary you built yourself

## Run it

```bash
cd Client
npm install
npm run desktop        # development window with hot reload
```

Build a release bundle:

```bash
npm run bundle
```

Artifacts appear under `src-tauri/target/release/bundle/`:

- macOS: `macos/Aether - Client.app`, plus a DMG
- Windows: `msi/` or `nsis/`
- Linux: `appimage/`, `deb/`, or `rpm/`

> On macOS, creating the DMG asks Finder for automation permission. If the shell
> cannot grant it, the `.app` is still built and the DMG step fails with
> "Not authorized to send Apple events to Finder". Allow your terminal under
> System Settings → Privacy & Security → Automation and rebuild, or run
> `npm run bundle:app`.

`.github/workflows/client.yml` runs the checks, then builds a universal macOS
bundle, an AppImage and a deb on Ubuntu, and an MSI and NSIS installer on
Windows. Pushing a `client-v*` tag publishes a prerelease with those artifacts; a
manual run uploads them as workflow artifacts instead. Code signing is not
configured.

## First run

1. Open Aether - Client. The **Engine** section reports whether a build is present.
2. If it is not, press **Download latest**. Progress, checksum, and install are
   reported on that screen.
3. Open **Tunnel** and press **Start tunnel**.
4. When the header says **Connected**, the proxy is live. Press **Check route**
   to send a real request through it; the reply reports WARP, the exit country,
   and the Cloudflare colo.
5. To put every app on the machine through the tunnel, switch on **Send every
   app through the tunnel** under **System traffic**. The first use downloads a
   bridge, then the system asks for administrator rights.

Point applications at the address shown under **Proxy**:

```bash
curl -x socks5h://127.0.0.1:1819 https://www.cloudflare.com/cdn-cgi/trace
```

## System-wide routing

A provisional mode for "I want the whole machine on the VPN". Aether stays what
it is, a SOCKS5 proxy; the client adds a TUN front end beside it.

- A pinned **sing-box** release opens a virtual interface, takes the default
  route, and hands every connection to `127.0.0.1:<bind port>`.
- The switch only works while the tunnel is connected, and it turns itself off
  when the tunnel stops, when the client quits, or when the client process
  disappears. On macOS, Windows and Linux, closing a live window hides it to the
  tray so both the tunnel and the system route keep running until Disconnect or
  Quit.
- The engine's own process is routed directly, so its path to the network cannot
  loop back into the interface it feeds. Local networks stay direct too.
- DNS is resolved through the tunnel (DNS over HTTPS via the proxy), not by the
  local resolver.
- **Per-app routing** is applied when System traffic turns on. The picker lists
  installed apps as process names: macOS reads each bundle's `CFBundleExecutable`
  and nested helper/XPC executables, Windows resolves Start Menu shortcuts to
  their `.exe` basenames, and Linux reads `.desktop` `Exec=` entries (including
  Flatpak). `only` routes just the selected processes through the proxy and leaves
  the rest, and their DNS, direct; `except` sends the selected processes and
  their DNS direct while the rest stay proxied. The engine always stays direct.
- **Auto check** runs each connection method in its own child process with its
  own `AETHER_*` environment, identity-file copies, and a free loopback port.
  It refuses to start while the tunnel or System traffic is active, and starting
  the tunnel or System traffic refuses while a check is running.
- Taking the default route needs root. On macOS the client uses
  `osascript ... with administrator privileges`, on Linux `pkexec`, on Windows
  an elevated PowerShell. The password is asked once, when the mode turns on.
  Turning it off uses a stop file, so no second prompt appears. The macOS helper
  moves the supervisor into its own session before the password dialog returns,
  because the elevated shell tears its children down when it exits.
- The password prompt is bounded: if it is not answered within three minutes the
  request is cancelled with a clear message instead of leaving the switch
  waiting forever.
- The bridge is verified against the SHA-256 GitHub publishes for the release.
  Intel macOS gets the publisher's legacy build, Linux gets the static musl
  build. Windows also needs `wintun.dll` from wintun.net, checked against a
  pinned hash.
- Data goes through `sing-box` and `wintun`; both are GPL-3.0 software and are
  downloaded at runtime, not redistributed in the bundle.

This is the one feature that changes the machine outside the app data folder.
If something goes wrong while it is on, stop it from the Tunnel view; if the
window is gone, the supervisor notices and restores the routes itself.

## Android

The same interface ships as an Android app, and the tunnel there is the system
VPN rather than a SOCKS proxy:

- The engine is compiled **into** the app and runs in-process, so there is no
  download and no separate binary.
- Pressing **Start tunnel** asks Android for VPN consent, then hands the tun
  descriptor to a small userspace TCP/IP bridge. By default every app on the
  phone follows it, without configuring a proxy; **Per-app routing** can instead
  send only selected apps through the VPN, or let selected apps bypass it and
  use Aether's local SOCKS5 proxy.
- An **Auto check** tab next to **Connections** tests all six connection
  methods at once in separate child processes on separate local ports, checks
  each with a real HTTPS request through its own proxy, and reports the
  working `aether ...` command. It runs only when started, and not while the
  VPN is up.
- Aether excludes its own package from the VPN, so the engine's connection to
  the network does not loop back through the interface it feeds.
- The Setup/Engine screen and the desktop-only **System traffic** switch are
  hidden; the proxy readout becomes the mode instead.
- **Copy** writes the activity log through the Android clipboard from the engine
  side. The WebView's own clipboard API is refused there even during a real tap.
- The Psiphon `pt/` transports are separate executables and are not bundled, so
  the Psiphon handshake is unavailable on Android. MASQUE and WireGuard are.

The Android-only sources live in `Client/android/` and are copied into the
generated Tauri project by `npm run android:prepare`; see
`Client/android/README.md` for how the pieces fit together. Build an APK with:

```bash
npm run android:init       # once, creates src-tauri/gen/android
AETHER_ABIS=arm64-v8a npm run android:prepare    # overlay + arm64 Auto check helper
npm run android -- --target aarch64
```

The CI job in `.github/workflows/client.yml` builds the same APK.

## The sections

The rail is numbered and follows the order of a decision, not the order of the
help text.

| # | Section | What lives there |
| --- | --- | --- |
| 01 | Tunnel | Start, stop, route check, live totals and rate, proxy address, per-app routing, engine log (copy or clear), a collapsed command line |
| 02 | Connection | Listen addresses, address family, counters, exit-country policy, reconnect, firewall mark |
| 02a | Auto check | Test every connection method at once and copy the working command |
| 03 | Protocol | Carrier, MASQUE transport, forced peers, gool and double-hop endpoints |
| 04 | Scan | Scan depth and obfuscation profile |
| 05 | MASQUE | Opener, server name, handshake relay, DNS, fragmentation, data check and timings |
| 06 | TLS | ECH and its resolver, verification, cipher suites, groups, GREASE, ALPS, padding |
| 07 | Tor | Placement, bridge discovery, pluggable transports, timeouts, log level |
| 08 | Psiphon | Placement, mode, region, CDN fronting, server entries, binary |
| 09 | Routing | Block and direct rules, rules file, server-name sniffing |
| 10 | Zero Trust | Team, service token or enrolment token, one-time email, organization gateway |
| 11 | Identity | Identity file paths, registration, API overrides |
| 12 | Advanced | Resource profile, log level, keepalives, timeouts, reconnect behaviour |
| 13 | Engine | Build, source, path, download, registration, exact environment |

Each section opens with the options most people touch and one disclosure holding
the rest, so a first run is a few controls rather than a hundred and twenty.

Every row names its flag and the variable it becomes, because those names are
what the engine's documentation and the project's issues use.

## How options reach the engine

The engine documents an environment variable for every flag, and treats the two
as equivalent. The client therefore sets **no command-line arguments at all**:
one registry in `src-tauri/src/fields.rs` describes every option, drives the
interface, and produces the child process environment. A flag without a registry
entry cannot exist, so parity is structural rather than hand-maintained.

`Engine → Exact settings` prints the environment the engine will receive, with
secrets masked. Copy it to reproduce a run from a shell.

The collapsed **Command line** under the activity log accepts a line the way you
would type it for the engine, for example
`aether --masque --turbo -4 --noize gfw`. It uses the same aliases and choices and
starts from the registry defaults, so the form ends up where a fresh engine run
with that line would: options the command does not name return to their defaults.
`--register` is reported rather than saved, because it is an action and not a
tunnel setting; registration keeps its own control.

`npm run check` proves the claim against the upstream source:

1. it regenerates the schema from the registry,
2. reads `aether/src/cli.rs`, collects every `AETHER_*` variable the
   parser writes, and fails if the registry is missing one or a flag maps to a
   variable it does not carry,
3. checks WCAG AA contrast for every token pair the interface uses, in both
   themes,
4. runs the interface tests against the real registry.

At the time of writing: 124 variables from `cli.rs`, 125 in the registry (the
extra is `RUST_LOG`), 139 flags resolved, none missing.

## How the app works

- **Engine resolution order:** custom path → `AETHER_BIN` → managed download →
  `aether` on `PATH` → a development build next to this repository.
- **Download:** GitHub Releases API → select the asset for the OS and CPU →
  stream with progress events → verify the SHA-256 recorded by GitHub, or the
  published `.sha256` asset → extract with the system `tar` → install the whole
  release folder into `<app data>/bin` (the engine, `pt/`, and `LICENCES/`) →
  mark the binaries executable → clear the macOS quarantine flag. The `pt/`
  folder has to travel with the engine: Aether looks for
  `psiphon-tunnel-core` beside itself and under `pt/`, and a binary copied out on
  its own breaks `--handshake-via` with "psiphon needs the psiphon-tunnel-core
  console client".
- **Process control:** `stdin` closed, its own process group on Unix, working
  directory inside the app data folder so identities persist. Inherited
  `AETHER_*`, `RUST_LOG`, and proxy variables are removed first; Aether - Client is the
  source of truth. Stop sends `SIGINT` to the group, then `SIGKILL` after a few
  seconds; Windows asks the system with `taskkill /T` and forces the tree with `/F`
  after the same grace. Neither the request nor the wait runs on the thread
  answering the interface, and no helper opens a console window. Closing the window
  stops the child.
- **When something goes wrong:** the run keeps one file, `client.log`, in the app
  data folder. It is replaced at start, the stop path writes its steps, and a panic
  keeps its message and backtrace — which is the only trace a windowed Windows build
  has, since it has no console to print to.
- **State:** the header word and the signal strip follow the supervisor's
  phases (`starting`, `connected`, `stopping`, `error`), not a timer.
- **Secrets:** service tokens and enrolment tokens travel through the
  environment, never argv, appear masked in the preview, and are kept in the
  session only.

## Settings

Preferences live in the webview's `localStorage` under `aetherclient.settings.v1`,
and the theme under `aetherclient.theme`. Secrets are stripped before writing, so a
service token does not survive a restart. The custom engine path is stored under
`aetherclient.binary`.

## Security notes

- The proxy listens on loopback by default. A non-loopback address is refused
  until **Allow LAN access** is enabled, because Aether's proxy has no
  authentication.
- Downloads are rejected on checksum mismatch and discarded.
- The app runs the official release binary. It does not build Aether itself.
- The bundle is not code-signed or notarized. On macOS, right-click → Open the
  first time, or sign the bundle with your own Developer ID. On Windows,
  SmartScreen warns about unsigned executables.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| Engine missing after download | The Engine view now reports download errors beside the buttons. On macOS, Gatekeeper may have blocked the child; the view shows the exact `xattr` command. |
| "address already in use" | Change the SOCKS5 address under Connection, or stop the other listener. |
| Connected but apps cannot browse | Use `socks5h://` (remote DNS), confirm the app speaks SOCKS5, and press **Check route**. |
| "psiphon needs the psiphon-tunnel-core console client" | The engine was installed by an older build that copied it out of its release folder. The Engine view says so when it notices the missing `pt/`; press **Download latest** to replace it. |
| System traffic switch is disabled | It needs a connected tunnel. Start the tunnel first. |
| System traffic fails to start | The password prompt was refused or left unanswered for three minutes. Turn the switch off and on again; the bridge's own log lines are shown in the error. |
| Counters read the same number | The totals are cumulative and only grow while traffic goes through the proxy. The small rate beside each total shows the current speed; an idle tunnel correctly reads `0 B/s`. |
| No internet while system traffic is on | Stop the tunnel; the routes come off with it. If the client was killed, start it again and stop the tunnel, or reboot. |
| Route check reports WARP off | Another proxy owns the port, or the tunnel is still starting. Wait and re-check. |
| The window vanishes after **Stop** | Read `client.log` in the app data folder (`%APPDATA%\aether.client.desktop` on Windows, `~/Library/Application Support/aether.client.desktop` on macOS). The last line is the step that ran; a panic is recorded there with its backtrace. |
| GitHub 403 | Anonymous API rate limit. Wait a few minutes, or set a binary you built. |
| No build for this platform | Build Aether from source and set the path under Engine → Custom engine path. |
| Strict network, nothing works | Try scan depth `thorough` or `ironclad`, an obfuscation profile such as `gfw`, MASQUE transport `h2`, or a `handshake via` region. |

## Development layout

```
Client/
  index.html                    static shell: header, rail, Tunnel view, Engine view
  src/main.ts                   schema-driven rendering, state, events, actions
  src/styles.css                tokens, layout, light and dark themes
  src-tauri/src/fields.rs       the option registry and the environment builder
  src-tauri/src/command.rs      a pasted engine command, applied to the registry
  src-tauri/src/binary.rs       resolve/download/verify/install the engine
  src-tauri/src/tunnel.rs       child supervision, logs, counters, readiness
  src-tauri/src/tun.rs          system-wide routing: bridge, config, supervisor
  src-tauri/src/lib.rs          Tauri commands and lifecycle
  scripts/check-parity.mjs      registry vs. upstream cli.rs
  scripts/check-contrast.mjs    token contrast, both themes
  demo/                         browser harness that renders the real interface
  tests/ui.test.ts              interface tests against the generated schema
```

Useful commands:

```bash
npm run check                                    # schema, parity, contrast, tests
npm run build                                    # type-check and bundle the front end
cargo test --manifest-path src-tauri/Cargo.toml
```

### Reviewing the interface without a window

`demo/` builds the real interface with the Tauri bridge replaced by a stand-in,
so it can be served and driven in a browser:

```bash
npx vite build --config demo/vite.config.ts
node demo/shots.mjs http://127.0.0.1:8899/ shots
node demo/audit.mjs http://127.0.0.1:8899/
```

`shots.mjs` renders and clicks the interface in headless Chrome and writes one
PNG per state to `shots/`. `audit.mjs` measures overflow at six widths, checks
accessible names and labels, pointer cursors, narrow touch targets, focus rings,
then clicks, toggles, selects, and types into every enabled control while
watching for page errors.

## Legal

The client is licensed under the **GNU Affero General Public License v3.0**, the
same license as Aether. See `LICENSE`.

The TUN bridge is `sing-box` (SagerNet), GPL-3.0-or-later, and on Windows the
`wintun` driver from WireGuard. Both are downloaded from their publishers at
runtime and are not part of this bundle or its license.

The Aether name and logo are covered by [TRADEMARK.md](../TRADEMARK.md). The icon
in `src-tauri/icons/` and the header mark are cropped from the project's own
`Docs/Aether_ar.png`, so the client carries the project's identity rather than a
separate one.

Builds produced here are unsigned. macOS asks for a right-click -> Open on first
launch, and Windows SmartScreen warns about an unknown publisher.
