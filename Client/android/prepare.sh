#!/usr/bin/env bash
# Copies the tracked Android overlay into the generated Tauri project.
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
echo "Applied the Aether Android overlay to $target"
