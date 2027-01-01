#!/usr/bin/env bash
# Build the NSH web console and sync the package into the Rust backend's
# static/console (embedded by build.rs). Run from frontend/ or the repo root.
set -euo pipefail
cd "$(dirname "$0")"

nsh check
nsh test
nsh package --target web

dest="$(dirname "$0")/../static/console"
rm -rf "$dest"
mkdir -p "$dest"
# Copy the whole package (subdirectories included), minus the pre-compressed
# variants and sourcemaps: the Rust server embeds and serves raw files only.
cp -R .nsh/out/CMCamara/. "$dest/"
find "$dest" -type f \( -name "*.br" -o -name "*.gz" -o -name "*.map" \) -delete
count="$(find "$dest" -type f | wc -l)"
echo "Synced $count files into static/console; rebuild the Rust binary to embed them."
