# Android overlay

The Tauri Android project in `src-tauri/gen/android/` is generated and gitignored. Anything
this app adds to it — the `VpnService`, its JNI bridge, the manifest entries and the status
bar insets — lives here instead, and `prepare.sh` copies it over the generated project.

```
Client/android/
  app/src/main/AndroidManifest.xml        VPN service, permissions, foreground service type
  app/src/main/java/aether/client/desktop/
    MainActivity.kt                       edge-to-edge with window insets padding
    AetherVpn.kt                          consent dialog + service control (called from Rust)
    AetherVpnService.kt                   VpnService, tun descriptor, tunnel notification
    AetherApps.kt                         launchable app list JSON for the per-app picker
    AetherVpnNative.kt                    JNI declarations the Rust side exports
    AetherTileService.kt                  Quick Settings connect tile
    AetherTileDialog.kt                   tile popup: status, connect/disconnect, open app
    AetherQuickActions.kt                 hands a tile tap to the interface in this process
    AetherNotifications.kt                POST_NOTIFICATIONS request, sequenced at connect
    AetherClipboard.kt                    system clipboard for the log's Copy action
  app/src/main/res/layout/aether_tile_dialog.xml
  app/src/main/res/layout/aether_notification.xml
                                                the tunnel notification's expanded RemoteViews
  app/src/main/res/layout/aether_notification_heads_up.xml
                                                its compact popup and collapsed row
  app/src/main/res/values/aether_quick.xml  tile strings, button styles and the dialog theme
  app/src/main/res/values*/aether_quick_colors.xml
                                           the interface palette, light and dark
  app/src/main/res/drawable/ic_aether_vpn.xml
  app/proguard-rules.pro                  keeps the JNI entry points in a minified build
  android.toolchain.cmake                 CMake toolchain for the C dependencies
  build.sh                                finds the NDK and runs `tauri android ...`
  prepare.sh                              applies the overlay
```

## How the tunnel works on Android

1. Rust starts the engine in-process (`aether::run_with`), which opens the usual SOCKS5
   listener on `127.0.0.1:1819`.
2. Rust calls `AetherVpn.start`, which shows the system consent dialog if needed and then
   starts `AetherVpnService` as a foreground service.
3. The service calls `VpnService.Builder.establish()`. It always leaves Aether's own
   package outside the VPN so the engine cannot loop through the tun, then applies the
   per-app routing choice (`all` by default, `only` for an allowlist, `except` to let
   selected apps bypass the VPN). It passes the tun descriptor to
   `AetherVpnNative.startTun`; the native code dups the descriptor and owns the copy.
4. Rust's `netstack-smoltcp` bridge reads IP packets from the descriptor, terminates TCP and
   UDP flows, and dials each one through the engine's SOCKS5 port.

## Per-app routing

The Run view carries a **Per-app routing** block on Android. `AetherApps.installed`
returns the launchable apps as `{ "package": ..., "label": ... }` JSON, through
`PackageManager.queryIntentActivities`; the manifest's `<queries>` element is what lets
Android 11+ see other packages. Aether itself is filtered out of the picker because the
engine must always stay outside its own VPN.

The selection is stored in the web view's `localStorage` under
`aetherclient.routing.v1` and sent on every start. `AetherVpn.start` receives
`socksPort`, `routingMode` and newline-separated `routingPackages`, passing them to the
service as `EXTRA_ROUTING_MODE` and `EXTRA_ROUTING_PACKAGES`. The Rust side normalizes the
mode and validates package names before starting the engine, and refuses `only` with no
usable selection. In the service:

- `all`: every app except Aether uses the VPN.
- `only`: the selected packages are added with `addAllowedApplication`; Aether and the
  rest are outside the VPN. If none of the selected packages is still installed the
  tunnel fails with a message instead of silently routing nothing.
- `except`: all apps except Aether use the VPN, and each selected package is removed with
  `addDisallowedApplication`. Those apps connect directly and can opt in to Aether's local
  SOCKS5 proxy (`127.0.0.1:<bind port>`).

Android rejects mixing the allow and disallow lists, so the modes never call both.
Packages that disappeared between selection and start are skipped.

## Auto check internet network

An **Auto check** tab sits beside **Connections** on Android. Starting it runs
`auto_check::run` in Rust, which tests each connection method — MASQUE over HTTP/3,
MASQUE over HTTP/2, WireGuard, gool, gool classic, and MASQUE-in-MASQUE —
simultaneously in separate child processes (`libaether_engine.so`, one per candidate)
through `aether::run_with`. The engine keeps its configuration in process-wide statics,
so each candidate gets its own process, environment, identity-file copy, and free
loopback SOCKS port; that lets all six start together instead of running serially. For
each candidate the engine environment is configured with the user's settings, with Tor,
Psiphon, an upstream proxy and registration forced off so they cannot hide which
carrier works. The check probes each candidate's SOCKS5 listener with a real HTTPS
request to Cloudflare's trace endpoint and only counts the method as working when the
response succeeds and reports `warp=on`. Startup races are retried until the listener
carries traffic, the engine exits, the candidate deadline expires, or the check is
cancelled.

A run emits `auto-check` events as each method starts (`running`) and reaches its
result, and `cancel_auto_check` kills every running child and marks unfinished methods
`cancelled`. A run refuses to start while the tunnel/VPN is up; starting the tunnel
likewise refuses while a check is active, and both sides re-check after claiming their
flag so they can never overlap. When finished, the tab lists the working methods and
offers a shell-safe `aether ...` command for each one, including the candidate's
protocol and transport flags plus the user's non-default, non-secret settings (the
copyable command keeps the user's own bind address, not the temporary test port). The
same tab and per-app routing block are available on desktop; there the check uses the
installed engine binary (or the custom engine path), and per-app routing is applied to the
sing-box bridge when System traffic turns on.

## Quick Settings

The tile is `AetherTileService`. On Android 13 and newer the app offers it to the panel
once, through the system's own add-tile prompt. While the tunnel is down, a tap queues a
`connect` request and brings the interface forward, because the engine settings live in the
web view and the first connect has to show the system's VPN consent prompt. While the tunnel is up,
a tap opens `AetherTileDialog` with the connected state, its uptime, Disconnect and Open
Aether. Long-pressing the tile opens the system's tile dialog; its settings button opens the
same popup through the `QS_TILE_PREFERENCES` intent filter.

The request crosses from the tile to the web view in two steps: `AetherQuickActions` holds
it in the app process, `MainActivity` passes it to Rust, and Rust keeps it until the
interface calls the `take_quick_action` command. That ordering makes a cold start from the
tile behave the same as one while the app is already running.

## Tunnel notification

While the tunnel is up the foreground service posts a custom notification: status lamp,
`Connected for …` uptime, the same Down/Up totals and per-second rates as the Run screen,
and `Disconnect` and `Open Aether` buttons. Counters come from
`AetherVpnNative.tunStats`, which exports the engine's own `aether::stats` values, so the
notification and the interface cannot drift apart. The service samples them every two
seconds and updates the same notification; `Disconnect` is a `PendingIntent` carrying
`ACTION_STOP`, the same path the Stop button uses.

The service starts on a quiet channel while the engine is still discovering a route and
moves to a high-importance, silent channel once Rust reports that the engine's SOCKS5
listener answers. High importance is what allows the heads-up popup; the channel itself is
silent, so the popup vibrates once and the repeated counter updates never alert again. The
popup and the collapsed shade use the compact layout (lamp, status, Down/Up pair and
Disconnect); the full readout opens when the notification is expanded. A new id carries the
popup because Android fixes a channel's importance when the notification is posted. On
Android 13 and newer, `AetherNotifications` asks for `POST_NOTIFICATIONS` at connect time,
before the VPN consent dialog, so the two prompts do not stack. A refusal does not block
the tunnel; it only means the notification is hidden.

## Build

```sh
cd Client
npm run build
npm run android:prepare          # after any `tauri android init`
npm run android -- --target aarch64 --debug
```

`npm run android` goes through `build.sh`, which locates the NDK (27.3.13750724 by
default, override with `ANDROID_NDK_VERSION`) and exports the variables the Tauri CLI,
`cc` and `boring-sys` each look at. It also sets `CMAKE_TOOLCHAIN_FILE` to
`android.toolchain.cmake`; see the comment at the top of that file for why the NDK's own
toolchain has to be the only one deciding on the C compiler.

`prepare.sh` must run before Gradle compiles, so a build that started before it was applied
needs to run again. The CI job applies the overlay between `tauri android init` and
`tauri android build`.

If an earlier build failed inside BoringSSL, remove its stale CMake cache once:
`rm -rf src-tauri/target/*/debug/build/boring-sys-*`.

## Psiphon on Android

Android 10+ refuses to execute a binary from writable app data, so the Psiphon console
client cannot live beside an extracted engine the way it does on the desktop. Instead
`build-psiphon.sh` cross-compiles it with the NDK and installs it as
`jniLibs/<abi>/libpsiphon-tunnel-core.so`; `prepare.sh` also turns on legacy native-library
packaging so the package manager extracts it into `nativeLibraryDir`, which is executable.
The engine already looks for `libpsiphon-tunnel-core.so` there through
`AETHER_NATIVE_LIB_DIR`.

`prepare.sh` builds all four ABIs when Go and the NDK are available and prints a warning
when they are not. Set `AETHER_PSIPHON_REQUIRED=1` to make a missing toolchain fatal (CI
does this for releases), or `AETHER_SKIP_PSIPHON=1` to skip the build entirely.

## Auto check engine helper

Auto check also needs a tiny standalone engine executable, `src-tauri/src/bin/aether-engine.rs`,
built by `android/build-engine.sh` and installed as `jniLibs/<abi>/libaether_engine.so`.
`prepare.sh` runs that script (it stops the build if the helper cannot be produced; set
`AETHER_SKIP_ENGINE=1` only to skip it deliberately). The helper defaults to a release
build for all four ABIs; keep `AETHER_PROFILE` in step with the app profile and narrow
`AETHER_ABIS` for a single-ABI build:

```sh
AETHER_SKIP_PSIPHON=1 AETHER_ABIS=arm64-v8a AETHER_PROFILE=debug npm run android:prepare
npm run android -- --apk --debug --target aarch64
```

For a signed release arm64 build use `AETHER_ABIS=arm64-v8a npm run android:prepare` and
then `npm run android -- --apk --target aarch64`. CI's release job leaves both variables
unset so every APK carries its own helper.

## Limits

- MASQUE and WireGuard are built into the app; Psiphon is the cross-compiled transport
  described above.
- DNS is sent to `1.1.1.1` through the tunnel, because the engine is the only resolver the
  app can reach. The VPN therefore advertises an IPv4 address, route and resolver only:
  Android still captures `::/0` so IPv6 cannot slip around the tunnel, but without an IPv6
  interface address or IPv6 resolver, apps retry over IPv4 instead of stalling on an
  address family the engine's SOCKS5 bridge does not dial.
