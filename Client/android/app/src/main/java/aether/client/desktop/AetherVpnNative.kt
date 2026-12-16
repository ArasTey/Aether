package aether.client.desktop

/**
 * The Rust side of the tunnel.
 *
 * `startTun` takes a borrow of an established descriptor: the native code duplicates it and
 * owns the copy, so the service stays free to close its own descriptor without pulling the
 * data plane out from under the bridge. `stopTun` is called when the service goes away,
 * including when the system revokes the VPN.
 */
object AetherVpnNative {
    external fun startTun(fd: Int, mtu: Int, socksPort: Int): Boolean
    external fun stopTun()
    external fun tunFailed(message: String)

    /** The engine's tunneled counters as `[up, down]` bytes, for the notification readout. */
    external fun tunStats(): LongArray

    /** A request from the Quick Settings tile: "connect", "disconnect" or "open". */
    external fun quickAction(action: String)
}
