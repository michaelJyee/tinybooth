#!/bin/sh
# Make the README's screenshots, in docs/images.
#
#   tools/make-screenshots.sh
#
# Renders the browser preview of the UI (fake devices, see preview-ui.sh) with
# headless Google Chrome, inside a drawn window frame.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
images="$root/docs/images"
chrome="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
[ -x "$chrome" ] || { echo "needs Google Chrome" >&2; exit 1; }

ui=$("$root/tools/preview-ui.sh")
# Transitions stand still in these renders (level meters would stay empty).
echo '* { transition: none !important; }' >> "$(dirname "$ui")/style.css"
mkdir -p "$images"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# shot NAME WIDTH HEIGHT STATE: one window, STATE being the preview's #options.
shot() {
  cat > "$work/$1.html" <<HTML
<!doctype html>
<style>
html, body { margin: 0; background: transparent; }
.window { position: absolute; left: 40px; top: 30px; width: $2px; height: $3px;
  border-radius: 12px; overflow: hidden;
  box-shadow: 0 0 0 1px rgba(128,128,128,.35), 0 12px 32px rgba(0,0,0,.28); }
iframe { width: 100%; height: 100%; border: 0; display: block; }
i { position: absolute; top: 22px; width: 14px; height: 14px; border-radius: 50%; }
</style>
<div class="window"><iframe src="file://$ui#$4"></iframe>
<i style="left:20px;background:#ff5f57"></i><i style="left:43px;background:#febc2e"></i><i style="left:66px;background:#28c840"></i></div>
HTML
  "$chrome" --headless=new --user-data-dir="$work/profile-$1" --disable-gpu --hide-scrollbars \
    --allow-file-access-from-files --default-background-color=00000000 \
    --force-device-scale-factor=2 --window-size=$(($2 + 80)),$(($3 + 90)) --virtual-time-budget=45000 \
    --screenshot="$images/$1.png" "file://$work/$1.html" >/dev/null 2>&1
  [ -s "$images/$1.png" ] || { echo "couldn't make $1.png" >&2; exit 1; }
}

shot recording 700 700 "podcast&record"
shot add-screen 700 800 "podcast&addscreen-pick&dark"
echo "made screenshots in docs/images"
