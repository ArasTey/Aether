#!/usr/bin/env bash
# Copies the tracked Android overlay into the generated Tauri project and, when the
# toolchains are present, bundles the Psiphon transport for every ABI.
#
# `Client/src-tauri/gen/` is gitignored, so anything hand-written there would be lost on a
# fresh clone or a `tauri android init`. The real sources live in `Client/android/`; this
# script lays them over the generated project after `tauri android build` has created it.
#
# Run it from anywhere: it resolves its own location. Safe to run repeatedly.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
target="$here/../src-tauri/gen/android"

if [[ ! -d "$target" ]]; then
  echo "No generated Android project at $target" >&2
  echo "Run 'npx tauri android build' (or 'init') once, then run this script again." >&2
  exit 1
fi

cp -R "$here/app/src/main/." "$target/app/src/main/"
cp "$here/app/proguard-rules.pro" "$target/app/proguard-rules.pro"

# The Psiphon console client is an executable, not a library: Android 10+ only allows
# executing files the package manager extracted into nativeLibraryDir. Gradle stores native
# libraries uncompressed and unreachable by `execve` by default, so opt into legacy
# packaging, which extracts them. The manifest carries the matching extractNativeLibs flag.
python3 - "$target/app/build.gradle.kts" <<'PY'
import re
import sys
from pathlib import Path

path = Path(sys.argv[1])
text = path.read_text()
if "useLegacyPackaging" in text:
    raise SystemExit(0)

match = re.search(r"^android\s*\{[^\n]*\n", text, re.MULTILINE)
if not match:
    raise SystemExit("prepare: could not find the android {} block in " + str(path))

block = (
    "    // The Psiphon transport is shipped as libpsiphon-tunnel-core.so. It has to be\n"
    "    // extracted into nativeLibraryDir to be executable on Android 10+.\n"
    "    packaging {\n"
    "        jniLibs {\n"
    "            useLegacyPackaging = true\n"
    "        }\n"
    "    }\n"
)
text = text[: match.end()] + block + text[match.end():]
path.write_text(text)
PY

# Build the transport into the generated project rather than into the tracked overlay, so
# binaries never end up in git. A missing Go/NDK is not fatal for a desktop-only checkout;
# CI sets AETHER_PSIPHON_REQUIRED=1 so an Android release cannot silently lose Psiphon.
if [[ "${AETHER_SKIP_PSIPHON:-0}" != "1" ]]; then
  if bash "$here/build-psiphon.sh" "$target/app/src/main/jniLibs"; then
    :
  elif [[ "${AETHER_PSIPHON_REQUIRED:-0}" == "1" ]]; then
    echo "prepare: Psiphon is required but could not be built" >&2
    exit 1
  else
    echo "prepare: Psiphon was not bundled; the region handshake will be unavailable on Android" >&2
  fi
fi

# Auto check runs one engine child per connection method so the candidates can start
# together on different ports. Ship that helper beside the Psiphon executable.
if [[ "${AETHER_SKIP_ENGINE:-0}" != "1" ]]; then
  if ! bash "$here/build-engine.sh" "$target/app/src/main/jniLibs"; then
    echo "prepare: could not build the Auto check engine helper" >&2
    exit 1
  fi
fi

echo "Applied the Aether Android overlay to $target"
