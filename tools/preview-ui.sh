#!/bin/sh
# Build a browser-only preview of the app UI (fake devices, no Rust needed).
#
#   tools/preview-ui.sh                 # writes target/ui-preview/index.html
#   open target/ui-preview/index.html   # then open it in any browser
#
# Add a hash for other states, e.g. index.html#select=fake-cam-0,fake-mic-0&record
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/target/ui-preview"
rm -rf "$out" && mkdir -p "$out"
cp "$root"/app/ui/* "$out"/
cp "$root"/app/ui-dev/*.js "$out"/
# Load the mock bridge before the app script.
sed 's|<script src="app.js"></script>|<script src="scenes.js"></script>\n  <script src="mock-tauri.js"></script>\n  <script src="app.js"></script>|' \
  "$root/app/ui/index.html" > "$out/index.html"
echo "$out/index.html"
