#!/usr/bin/env bash
# Run a Tauri Android command with the NDK environment the Rust build needs.
#
# Usage (through npm, from Client/):
#   npm run android -- --apk --debug --target aarch64
#   npm run android -- dev --target aarch64
#
# It exports the NDK location three ways because different pieces disagree:
# the Tauri CLI reads NDK_HOME, boring-sys (behind the engine's TLS) reads
# ANDROID_NDK_HOME, and the cc crate accepts either. It also points
# CMAKE_TOOLCHAIN_FILE at android/android.toolchain.cmake, which keeps the
# NDK's own toolchain in charge of the C compiler; see that file for the story.

set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
client="$(cd "$here/.." && pwd)"

# The version the project is tested against. Override with ANDROID_NDK_VERSION.
version="${ANDROID_NDK_VERSION:-27.3.13750724}"

ndk=""
for sdk in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" \
           "$HOME/Library/Android/sdk" "$HOME/Android/Sdk"; do
  [ -n "$sdk" ] || continue
  if [ -d "$sdk/ndk/$version" ]; then
    ndk="$sdk/ndk/$version"
    break
  fi
done
if [ -z "$ndk" ]; then
  for candidate in "${NDK_HOME:-}" "${ANDROID_NDK_HOME:-}"; do
    if [ -n "$candidate" ] && [ -d "$candidate" ]; then
      ndk="$candidate"
      break
    fi
  done
fi
if [ -z "$ndk" ]; then
  cat >&2 <<EOF
No Android NDK found.

Looked for ndk/$version under ANDROID_HOME, ANDROID_SDK_ROOT,
~/Library/Android/sdk and ~/Android/Sdk, then fell back to NDK_HOME and
ANDROID_NDK_HOME.

Install it with `sdkmanager "ndk;$version"` or point ANDROID_NDK_HOME at a
local install.
EOF
  exit 1
fi

export NDK_HOME="$ndk"
export ANDROID_NDK_HOME="$ndk"
export ANDROID_NDK_ROOT="$ndk"
export CMAKE_TOOLCHAIN_FILE="$here/android.toolchain.cmake"

# Gradle wants a JDK it can run; a stale JAVA_HOME from another install is a common way to
# fail late, after the Rust half has already succeeded. Fall back to the macOS JDK 17.
if [ -n "${JAVA_HOME:-}" ] && [ ! -d "$JAVA_HOME" ] && [ -x /usr/libexec/java_home ]; then
  if jdk="$(/usr/libexec/java_home -v 17 2>/dev/null)"; then
    export JAVA_HOME="$jdk"
  fi
fi

cd "$client"
exec npx tauri android "$@"
