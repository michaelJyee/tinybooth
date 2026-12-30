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
# Transitions stand still in these renders (level meters would stay empty),
# and blinking dots would be caught half faded. (Reduced motion, below, is for
# the QR code: complete, not still forming.)
echo '*, *::before { transition: none !important; animation: none !important; }' >> "$(dirname "$ui")/style.css"
mkdir -p "$images"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# render NAME WIDTH HEIGHT: $work/NAME.html to docs/images/NAME.png, at 2x.
render() {
  "$chrome" --headless=new --user-data-dir="$work/profile-$1" --disable-gpu --hide-scrollbars \
    --force-prefers-reduced-motion --allow-file-access-from-files --default-background-color=00000000 \
    --force-device-scale-factor=2 --window-size="$2,$3" --virtual-time-budget=60000 \
    --screenshot="$images/$1.png" "file://$work/$1.html" >/dev/null 2>&1
  [ -s "$images/$1.png" ] || { echo "couldn't make $1.png" >&2; exit 1; }
}

cat > "$work/window.css" <<'CSS'
html, body { margin: 0; background: transparent; font-family: -apple-system, sans-serif; }
.window { position: absolute; border-radius: 12px; overflow: hidden;
  box-shadow: 0 0 0 1px rgba(128,128,128,.35), 0 12px 32px rgba(0,0,0,.28); }
iframe { width: 100%; height: 100%; border: 0; display: block; }
i { position: absolute; top: 22px; left: 20px; width: 14px; height: 14px; border-radius: 50%;
  background: #ff5f57; box-shadow: 23px 0 #febc2e, 46px 0 #28c840; }
CSS

# The recording, and the folder of files it makes.
cat > "$work/recording.html" <<HTML
<!doctype html>
<meta charset="utf-8">
<link rel="stylesheet" href="window.css">
<style>
.stage { position: absolute; inset: 0; border-radius: 20px; overflow: hidden;
  background: radial-gradient(circle at 85% 10%, #ff9d6c 0, transparent 50%),
    radial-gradient(circle at 10% 95%, #2f6fe0 0, transparent 55%), linear-gradient(135deg, #5b4bc4, #b8508f); }
.window { box-shadow: 0 0 0 1px rgba(255,255,255,.14), 0 24px 60px rgba(0,0,0,.45); }
.folder { background: #232326; color: #f2f2f4; }
.folder h2 { margin: 0; padding: 19px 0 17px 92px; font-size: 15px; line-height: 20px; border-bottom: 1px solid #36363b; }
.files { display: grid; grid-template-columns: 1fr 1fr; gap: 20px 18px; padding: 22px; }
.file { text-align: center; font-size: 13px; }
.pic { height: 104px; margin-bottom: 8px; border-radius: 8px; overflow: hidden; background: #303036;
  display: flex; align-items: center; justify-content: center; gap: 3px; }
.pic img { width: 100%; height: 100%; object-fit: cover; display: block; }
.pic b { width: 4px; border-radius: 2px; background: #32d74b; }
.pic pre { margin: 0; font: 11px/1.5 ui-monospace, Menlo, monospace; text-align: left; color: #b9b9c2; }
</style>
<div class="stage">
  <div class="window" style="left:44px;top:44px;width:660px;height:852px">
    <iframe src="file://$ui#podcast&hero&record&dark&fast=8"></iframe><i></i></div>
  <div class="window folder" style="left:740px;top:208px;width:396px;height:524px">
    <i></i><h2>recording_1</h2><div class="files" id="files"></div></div>
</div>
<script src="file://$(dirname "$ui")/scenes.js"></script>
<script>
const video = (kind, label) => '<img src="' + previewScene({ kind, label, app: null }) + '">';
const sound = (seed) => Array.from({ length: 19 }, (_, i) =>
  '<b style="height:' + Math.round(10 + 58 * Math.abs(Math.sin(i * 1.7 + seed) * Math.sin(i * 0.45 + seed))) + 'px"></b>').join("");
document.getElementById("files").innerHTML = [
  ["cam0-host.mov", video("camera", "cam0")], ["cam1-guest.mov", video("camera", "cam1")],
  ["mic0-host.wav", sound(1)], ["mic1-guest.wav", sound(2.4)],
  ["screen0-slides.mov", video("screen", "screen0")],
  ["session.json", '<pre>{ "tracks": [\n  { "label": "cam0",\n    "start_offset_ms":\n      412.7 }, …</pre>'],
].map(([name, pic]) => '<div class="file"><div class="pic">' + pic + '</div>' + name + '</div>').join("");
</script>
HTML
render recording 1180 940

# Picking screens, in light mode.
cat > "$work/add-screen.html" <<HTML
<!doctype html>
<link rel="stylesheet" href="window.css">
<div class="window" style="left:40px;top:30px;width:700px;height:800px">
  <iframe src="file://$ui#podcast&phone&addscreen-pick"></iframe><i></i></div>
HTML
render add-screen 780 890
# The phone remote: the code on the Mac, then the phone's page before and while
# recording. The page is the real one, with the Mac's answers made up.
mkdir "$work/remote"
cp "$root"/app/remote/* "$root/app/ui/icon.svg" "$work/remote/"
echo '*, *::before { transition: none !important; animation: none !important; }' >> "$work/remote/remote.css"
cat > "$work/remote/mac.js" <<'JS'
{ // a block, to keep these names apart from the page's own
const state = location.search.slice(1); // of the page
const input = (kind, name, bits) => ({ kind, name, available: true, health: "good", problem: null,
  rate: kind === "camera" ? 30 : 48000, bits_per_second: bits });
const inputs = [input("camera", "Host camera", 24e6), input("camera", "Guest camera", 22e6),
  input("microphone", "Host mic", 1536e3), input("microphone", "Guest mic", 1536e3)];
if (state === "problem") Object.assign(inputs[3], { health: "dropping", problem: "data lost" });
const recording = { phase: "recording", take: 1, elapsed_ms: 767300, profile: "Podcast", last: null, inputs };
const idle = { ...recording, phase: "idle", take: 0, elapsed_ms: null };
const saved = { ...idle, take: 1, last: { started: true, duration_ms: 767300, files: 4, failed: 0, lossy: false, error: null } };
let asked = 0;
window.fetch = async () => {
  const first = asked++ === 0; // "saved" and "lost" only show after a recording
  if (state === "lost" && !first) throw new TypeError("out of reach");
  return new Response(JSON.stringify(state === "ready" ? idle : state === "saved" && !first ? saved : recording));
};
// "Saved" goes away after a few seconds: not here.
const later = window.setTimeout;
window.setTimeout = (run, ms) => (ms === 8000 ? 0 : later(run, ms));
}
JS
sed 's|<script src="remote.js">|<script src="mac.js"></script><script src="remote.js">|' \
  "$root/app/remote/index.html" > "$work/remote/index.html"
cat > "$work/phones.css" <<'CSS'
.stage { position: absolute; inset: 0; border-radius: 20px; overflow: hidden;
  background: radial-gradient(circle at 85% 10%, #ff9d6c 0, transparent 50%),
    radial-gradient(circle at 10% 95%, #2f6fe0 0, transparent 55%), linear-gradient(135deg, #5b4bc4, #b8508f); }
.window { box-shadow: 0 0 0 1px rgba(255,255,255,.14), 0 24px 60px rgba(0,0,0,.45); }
.phone { position: absolute; top: 60px; width: 330px; height: 680px; box-sizing: border-box; padding: 44px 0 14px;
  border: 9px solid #111114; border-radius: 52px; overflow: hidden; background: #f6f6f7;
  box-shadow: 0 24px 60px rgba(0,0,0,.45); }
.phone::before { content: ""; position: absolute; top: 11px; left: 50%; width: 88px; height: 25px; margin-left: -44px;
  border-radius: 13px; background: #111114; }
CSS
cat > "$work/phone-remote.html" <<HTML
<!doctype html>
<link rel="stylesheet" href="window.css">
<link rel="stylesheet" href="phones.css">
<div class="stage">
  <div class="window" style="left:44px;top:44px;width:620px;height:712px">
    <iframe src="file://$ui#podcast&hero&remote"></iframe><i></i></div>
  <div class="phone" style="left:704px"><iframe src="remote/index.html?ready#key"></iframe></div>
  <div class="phone" style="left:1066px"><iframe src="remote/index.html?recording#key"></iframe></div>
</div>
HTML
render phone-remote 1440 800

# What else the phone can show.
cat > "$work/phone-states.html" <<'HTML'
<!doctype html>
<link rel="stylesheet" href="window.css">
<link rel="stylesheet" href="phones.css">
<div class="stage">
  <div class="phone" style="left:60px"><iframe src="remote/index.html?problem#key"></iframe></div>
  <div class="phone" style="left:425px"><iframe src="remote/index.html?saved#key"></iframe></div>
  <div class="phone" style="left:790px"><iframe src="remote/index.html?lost#key"></iframe></div>
</div>
HTML
render phone-states 1180 800
echo "made screenshots in docs/images"
