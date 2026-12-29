#!/bin/sh
# Make the app's icon files from app/icons/icon.svg.
#
#   tools/make-icons.sh
#
# Renders the SVG with Google Chrome (headless), then makes the PNG sizes with
# sips and icon.icns with iconutil (both built into macOS). Like other Mac
# app icons, the artwork fills 824 of the 1024 pixels, leaving a transparent
# margin, so it matches the size of the icons around it in the Dock.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
icons="$root/app/icons"
chrome="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
[ -x "$chrome" ] || { echo "needs Google Chrome to render the SVG" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat > "$work/page.html" <<HTML
<!doctype html>
<style>html, body { margin: 0; background: transparent; }
img { position: absolute; left: 100px; top: 100px; width: 824px; height: 824px; }</style>
<img src="file://$icons/icon.svg">
HTML
"$chrome" --headless=new --user-data-dir="$work/profile" --disable-gpu --hide-scrollbars \
  --default-background-color=00000000 --force-device-scale-factor=1 --window-size=1024,1024 \
  --screenshot="$icons/icon.png" "file://$work/page.html" >/dev/null 2>&1

sips -z 32 32 "$icons/icon.png" --out "$icons/32x32.png" >/dev/null
sips -z 128 128 "$icons/icon.png" --out "$icons/128x128.png" >/dev/null
sips -z 256 256 "$icons/icon.png" --out "$icons/128x128@2x.png" >/dev/null

set_dir="$work/icon.iconset"
mkdir "$set_dir"
for size in 16 32 128 256 512; do
  sips -z $size $size "$icons/icon.png" --out "$set_dir/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$icons/icon.png" --out "$set_dir/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$set_dir" -o "$icons/icon.icns"
# The app window shows the icons too (in its header).
cp "$icons/icon.svg" "$icons/icon-animated.svg" "$root/app/ui/"
echo "made icons in app/icons"
