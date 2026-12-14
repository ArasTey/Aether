# The tunnel classes are reached from the manifest, from a JNI lookup by name, and from
# Rust. Keep their names so `find_class("aether/client/desktop/AetherVpn")` and the
# `Java_aether_client_desktop_AetherVpnNative_*` symbols still resolve in a release build.
-keep class aether.client.desktop.AetherVpn { *; }
-keep class aether.client.desktop.AetherVpnNative { *; }
-keep class aether.client.desktop.AetherVpnService { *; }
-keep class aether.client.desktop.MainActivity { *; }
-keepclasseswithmembernames class * { native <methods>; }
