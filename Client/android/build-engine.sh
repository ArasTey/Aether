#!/usr/bin/env bash
# Build the standalone Auto check engine helper for Android and install it into jniLibs.
#
# The engine keeps its configuration in process-wide statics, so the Auto check cannot run
# two candidates inside one process. This builds the tiny `aether-engine` binary (which
# calls the same `aether::run_with` entry point) per ABI and installs it as
# `jniLibs/<abi>/libaether_engine.so`, beside the Psiphon executable. Auto check then
# starts one child per connection method with its own environment, identity copies and
# loopback port.
#
# Usage:
#   bash build-engine.sh [output-jniLibs-dir] [abi ...]
#
# Defaults to all four ABIs. Set AETHER_ABIS="arm64-v8a" to build only arm64, and
# AETHER_PROFILE=debug to match a debug app build (release is the default).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
client="$(cd "$here/.." && pwd)"

out="${1:-$here/../src-tauri/gen/android/app/src/main/jniLibs}"
if [[ $# -gt 0 ]]; then shift; fi
abis=("$@")
if [[ ${#abis[@]} -eq 0 && -n "${AETHER_ABIS:-}" ]]; then
  # shellcheck disable=SC2206
  abis=(${AETHER_ABIS})
fi
if [[ ${#abis[@]} -eq 0 ]]; then
  abis=(arm64-v8a armeabi-v7a x86 x86_64)
fi

profile="${AETHER_PROFILE:-release}"
case "$profile" in
  release) profile_flag=(--release) ;;
  debug)   profile_flag=() ;;
  *)
    echo "build-engine: unknown AETHER_PROFILE '$profile' (use release or debug)" >&2
    exit 2
    ;;
esac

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
  echo "build-engine: no Android NDK $version; set ANDROID_NDK_HOME" >&2
  exit 1
fi

host_bin=""
for candidate in "$ndk"/toolchains/llvm/prebuilt/*/bin; do
  if [ -d "$candidate" ]; then
    host_bin="$candidate"
    break
  fi
done
if [ -z "$host_bin" ]; then
  echo "build-engine: no LLVM toolchain under $ndk/toolchains/llvm/prebuilt" >&2
  exit 1
fi

api=24

abi_target() {
  case "$1" in
    arm64-v8a) echo aarch64-linux-android ;;
    armeabi-v7a) echo armv7-linux-androideabi ;;
    x86) echo i686-linux-android ;;
    x86_64) echo x86_64-linux-android ;;
    *) return 1 ;;
  esac
}

abi_clang_prefix() {
  case "$1" in
    arm64-v8a) echo aarch64-linux-android ;;
    armeabi-v7a) echo armv7a-linux-androideabi ;;
    x86) echo i686-linux-android ;;
    x86_64) echo x86_64-linux-android ;;
    *) return 1 ;;
  esac
}

mkdir -p "$out"

for abi in "${abis[@]}"; do
  target="$(abi_target "$abi")" || {
    echo "build-engine: unknown ABI $abi" >&2
    exit 2
  }
  clang="$host_bin/$(abi_clang_prefix "$abi")${api}-clang"
  if [[ ! -x "$clang" ]]; then
    echo "build-engine: no compiler at $clang" >&2
    exit 2
  fi
  cxx="${clang}++"
  ar="$host_bin/llvm-ar"
  ranlib="$host_bin/llvm-ranlib"
  key="${target//-/_}"
  upper="$(echo "$target" | tr '[:lower:]-' '[:upper:]_')"

  echo "build-engine: building aether-engine for $abi ($target, $profile)" >&2
  env \
    NDK_HOME="$ndk" \
    ANDROID_NDK_HOME="$ndk" \
    ANDROID_NDK_ROOT="$ndk" \
    CMAKE_TOOLCHAIN_FILE="$here/android.toolchain.cmake" \
    "CC_${key}=$clang" \
    "CXX_${key}=$cxx" \
    "AR_${key}=$ar" \
    "RANLIB_${key}=$ranlib" \
    "CARGO_TARGET_${upper}_LINKER=$clang" \
    cargo build \
      --manifest-path "$client/src-tauri/Cargo.toml" \
      --bin aether-engine \
      --features android-engine \
      --target "$target" \
      "${profile_flag[@]}"

  src="$client/src-tauri/target/$target/$profile/aether-engine"
  if [[ ! -f "$src" ]]; then
    echo "build-engine: cargo did not produce $src" >&2
    exit 1
  fi
  dest="$out/$abi/libaether_engine.so"
  mkdir -p "$out/$abi"
  cp -f "$src" "$dest"
  chmod 755 "$dest"
  echo "build-engine: installed $dest" >&2
done
