#!/usr/bin/env bash
# Build psiphon-tunnel-core for Android and install it into the app's jniLibs.
#
# On Android 10+ SELinux refuses to execute files in writable app data, so the console
# client has to travel as a native library: Gradle packs it into lib/<abi>/, the package
# manager extracts it into nativeLibraryDir, and the engine finds it there as
# libpsiphon-tunnel-core.so (see aether/src/psiphon.rs). This script builds one PIE
# executable per ABI with the NDK and the engine's own psiphon-build.sh.
#
# Usage (from Client/android, or through prepare.sh):
#   bash build-psiphon.sh [output-jniLibs-dir] [abi ...]
#
# Defaults to all four ABIs and the generated project's jniLibs. Set AETHER_SKIP_PSIPHON=1
# to skip it on a machine without Go or the NDK.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
builder="$root/psiphon-build.sh"

out="${1:-$here/../src-tauri/gen/android/app/src/main/jniLibs}"
if [[ $# -gt 0 ]]; then shift; fi
abis=("$@")
if [[ ${#abis[@]} -eq 0 ]]; then
  abis=(arm64-v8a armeabi-v7a x86 x86_64)
fi

if [[ "${AETHER_SKIP_PSIPHON:-0}" == "1" ]]; then
  echo "build-psiphon: skipped by AETHER_SKIP_PSIPHON" >&2
  exit 0
fi

if [[ ! -f "$builder" ]]; then
  echo "build-psiphon: no $builder" >&2
  exit 1
fi
if ! command -v go >/dev/null 2>&1; then
  echo "build-psiphon: no go toolchain on PATH; install Go to bundle Psiphon" >&2
  exit 1
fi

# The same NDK lookup as build.sh, so local builds and CI agree.
version="${ANDROID_NDK_VERSION:-27.3.13750724}"
ndk=""
for sdk in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" \
           "$HOME/Library/Android/sdk" "$HOME/Android/Sdk"; do
  [[ -n "$sdk" ]] || continue
  if [[ -d "$sdk/ndk/$version" ]]; then
    ndk="$sdk/ndk/$version"
    break
  fi
done
if [[ -z "$ndk" ]]; then
  for candidate in "${NDK_HOME:-}" "${ANDROID_NDK_HOME:-}"; do
    if [[ -n "$candidate" && -d "$candidate" ]]; then
      ndk="$candidate"
      break
    fi
  done
fi
if [[ -z "$ndk" ]]; then
  echo "build-psiphon: no Android NDK $version; set ANDROID_NDK_HOME" >&2
  exit 1
fi

prebuilt="$ndk/toolchains/llvm/prebuilt"
first_clang="$(find "$prebuilt" -maxdepth 4 -name clang ! -type d 2>/dev/null | head -1)"
host_bin=""
if [[ -n "$first_clang" ]]; then
  host_bin="$(dirname "$first_clang")"
fi
if [[ -z "$host_bin" ]]; then
  echo "build-psiphon: no clang under $prebuilt" >&2
  exit 1
fi

api=24

abi_goarch() {
  case "$1" in
    arm64-v8a) echo arm64 ;;
    armeabi-v7a) echo arm ;;
    x86) echo 386 ;;
    x86_64) echo amd64 ;;
    *) return 1 ;;
  esac
}

abi_cc() {
  case "$1" in
    arm64-v8a) echo "$host_bin/aarch64-linux-android${api}-clang" ;;
    armeabi-v7a) echo "$host_bin/armv7a-linux-androideabi${api}-clang" ;;
    x86) echo "$host_bin/i686-linux-android${api}-clang" ;;
    x86_64) echo "$host_bin/x86_64-linux-android${api}-clang" ;;
  esac
}

abi_goarm() {
  case "$1" in
    armeabi-v7a) echo 7 ;;
    *) echo "" ;;
  esac
}

mkdir -p "$out"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

for abi in "${abis[@]}"; do
  goarch="$(abi_goarch "$abi")" || {
    echo "build-psiphon: unknown ABI $abi" >&2
    exit 2
  }
  cc="$(abi_cc "$abi")"
  if [[ ! -x "$cc" ]]; then
    echo "build-psiphon: no compiler at $cc" >&2
    exit 2
  fi

  dest="$work/$abi"
  mkdir -p "$dest"
  echo "build-psiphon: building psiphon-tunnel-core for $abi ($goarch)"
  CC="$cc" bash "$builder" android "$goarch" "$dest" "$(abi_goarm "$abi")"

  mkdir -p "$out/$abi"
  install -m 0755 "$dest/psiphon-tunnel-core" "$out/$abi/libpsiphon-tunnel-core.so"
  echo "build-psiphon: $abi -> $out/$abi/libpsiphon-tunnel-core.so"
done

echo "build-psiphon: done"
