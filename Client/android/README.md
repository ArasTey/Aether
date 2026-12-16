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
3. The service calls `VpnService.Builder.establish()`, excludes its own package with
   `addDisallowedApplication`, and passes the tun descriptor to
   `AetherVpnNative.startTun`. The native code dups the descriptor and owns the copy.
4. Rust's `netstack-smoltcp` bridge reads IP packets from the descriptor, terminates TCP and
   UDP flows, and dials each one through the engine's SOCKS5 port.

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

## Limits

- MASQUE and WireGuard are built into the app; Psiphon is the cross-compiled transport
  described above.
- DNS is sent to `1.1.1.1` through the tunnel, because the engine is the only resolver the
  app can reach.
