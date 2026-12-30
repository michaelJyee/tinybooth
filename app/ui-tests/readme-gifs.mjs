// Makes the README's animations, in docs/images.
//
//   cd app/ui-tests && npm ci && node readme-gifs.mjs     (needs Chrome and ffmpeg)
//   node readme-gifs.mjs recording add-screen             (only these)
//   OUT=/some/folder node readme-gifs.mjs                 (somewhere else)
//
// The app's pages are the real ones, with made-up devices. Their clocks are
// stepped one frame at a time, so the result is smooth however slow this
// computer is.
import { execFile, execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { chromium } from "@playwright/test";

const root = fileURLToPath(new URL("../..", import.meta.url));
const out = process.env.OUT || join(root, "docs/images");
const FRAME_MS = 80; // GIFs count in hundredths of a second
const TYPES = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".svg": "image/svg+xml" };

// ------------------------------------------------- what every scene stands on --

const stage = ({ width, height, mac, css = "", html = "", js = "" }) => `<!doctype html><meta charset="utf-8"><style>
* { box-sizing: border-box; }
body { margin: 0; width: ${width}px; height: ${height}px; background: #4c4a9c; position: relative; overflow: hidden;
  font-family: -apple-system, sans-serif; }
iframe { width: 100%; height: 100%; border: 0; display: block; }
.window { position: absolute; border-radius: 12px; overflow: hidden; background: #f6f6f7; }
.window i { position: absolute; top: 22px; left: 20px; width: 14px; height: 14px; border-radius: 50%;
  background: #ff5f57; box-shadow: 23px 0 #febc2e, 46px 0 #28c840; }
#touch { pointer-events: none; position: absolute; z-index: 9; width: 46px; height: 46px; margin: -23px; border-radius: 50%; display: none;
  background: rgba(60,60,70,.45); border: 2px solid rgba(255,255,255,.9); }
#cursor { pointer-events: none; position: absolute; z-index: 9; width: 24px; height: 30px; display: none; }
${css}</style>
<div class="window" style="${mac.style}"><iframe id="mac" src="/mac/index.html#${mac.options}"></iframe><i></i></div>
${html}
<div id="touch"></div>
<svg id="cursor" viewBox="0 0 24 30"><path d="M2 2v21l5.2-4.6 3.4 8 3.8-1.6-3.4-7.8H18z" fill="#111" stroke="#fff" stroke-width="1.8" stroke-linejoin="round"/></svg>
<script>
const $ = (id) => document.getElementById(id);
const mac = () => $("mac").contentWindow;
${js}</script>`;

/** Opens a stage, and gives a scene what it needs to act and to be filmed. */
async function open(browser, name, setting, work) {
  const { width, height } = setting;
  const page = await browser.newPage({ viewport: { width, height }, colorScheme: "light" });
  page.on("pageerror", (e) => { throw e; });
  await page.route("**/*", (route) => {
    const { pathname } = new URL(route.request().url());
    if (pathname === "/") return route.fulfill({ contentType: "text/html", body: stage(setting) });
    const file = pathname.startsWith("/mac/") ? join(root, "target/ui-preview", pathname.slice(5))
      : pathname === "/phone/icon.svg" ? join(root, "app/ui/icon.svg")
        : join(root, "app/remote", pathname.slice(7));
    return route.fulfill({ contentType: TYPES[extname(file)], body: readFileSync(file) });
  });
  // The same "random" numbers every time.
  await page.addInitScript("{ let n = 7; Math.random = () => (n = (n * 16807) % 2147483647) / 2147483647; }");
  if (setting.init) await page.addInitScript(setting.init);
  await page.clock.install({ time: new Date("2026-01-01T10:00:00") });
  await page.goto("http://192.168.1.23:8466/");
  await page.clock.pauseAt(new Date("2026-01-01T10:01:00")); // from here, only `step` moves it

  /** Let `ms` pass on every page, CSS animations included. */
  const step = async (ms) => {
    await page.clock.runFor(ms);
    for (const frame of page.frames()) {
      await frame.evaluate((dt) => {
        for (const a of document.getAnimations()) {
          a.pause();
          a.at = (a.at ?? 0) + dt;
          if (a.at >= a.effect.getComputedTiming().endTime) a.finish();
          else a.currentTime = a.at;
        }
      }, ms).catch(() => {}); // a page that's just being replaced
    }
    await page.evaluate(() => window.look?.());
  };
  let frames = 0;
  const shoot = async () => {
    await step(FRAME_MS);
    await page.screenshot({ path: join(work, `${name}-${String(frames++).padStart(4, "0")}.png`) });
  };
  const film = async (ms) => { for (let t = 0; t < ms; t += FRAME_MS) await shoot(); };

  // A finger, on the phone.
  const touch = async (locator) => {
    const box = await locator.boundingBox();
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    await page.evaluate(([left, top]) => Object.assign(document.getElementById("touch").style,
      { display: "block", left: `${left}px`, top: `${top}px` }), [x, y]);
    await page.mouse.move(x, y);
  };
  const lift = () => page.evaluate(() => { document.getElementById("touch").style.display = "none"; });
  const tap = async (locator, action) => {
    await touch(locator);
    await film(320);
    await (action ? action() : (async () => { await page.mouse.down(); await page.mouse.up(); })());
    await film(80);
    await lift();
  };

  // A mouse, on the Mac.
  let at = [width * 0.55, height * 0.6];
  const put = async ([x, y]) => {
    at = [x, y];
    await page.evaluate(([left, top]) => Object.assign(document.getElementById("cursor").style,
      { display: "block", left: `${left - 2}px`, top: `${top - 2}px` }), at);
    await page.mouse.move(x, y);
  };
  const point = async (locator, [across, down] = [0.5, 0.5], ms = 560) => {
    const box = await locator.boundingBox();
    const from = at;
    const to = [box.x + box.width * across, box.y + box.height * down];
    for (let t = FRAME_MS; t <= ms; t += FRAME_MS) {
      const k = t / ms;
      const eased = k * k * (3 - 2 * k);
      await put([0, 1].map((i) => from[i] + (to[i] - from[i]) * eased));
      await shoot();
    }
  };
  const click = async (locator, where) => {
    await point(locator, where);
    await film(160);
    await page.mouse.down();
    await film(80);
    await page.mouse.up();
  };

  return {
    page, step, film, touch, lift, tap, put, point, click,
    mac: page.frameLocator("#mac"), phone: page.frameLocator("#phone"),
    frames: () => frames,
  };
}

// ---------------------------------------------------------------- the scenes --

const SCENES = {};

// Scanning the code on the Mac with a phone, then starting and stopping a
// recording from it.
SCENES["phone-remote"] = {
  width: 1064, height: 780, colors: 160,
  mac: { style: "left:32px;top:34px;width:620px;height:712px", options: "podcast&hero" },
  css: `.phone { position: absolute; left: 696px; top: 50px; width: 336px; height: 680px; border: 9px solid #111114;
  border-radius: 52px; overflow: hidden; background: #f6f6f7; }
.page { position: absolute; inset: 0; padding: 44px 0 14px; }
.island { position: absolute; top: 11px; left: 50%; width: 88px; height: 25px; margin-left: -44px; border-radius: 13px;
  background: #111114; z-index: 3; }
.camera { position: absolute; inset: 0; background: #1b1b22; z-index: 2; }
.view { position: absolute; left: 34px; top: 170px; width: 250px; height: 250px; border-radius: 14px; background: #f6f6f7;
  display: flex; align-items: center; justify-content: center; }
.view canvas { width: 222px; height: 222px; }
.view b { position: absolute; width: 34px; height: 34px; border: 4px solid #ffd60a; opacity: 0; }
.seen .view b { opacity: 1; }
.view b:nth-of-type(1) { left: -9px; top: -9px; border-right: 0; border-bottom: 0; border-top-left-radius: 12px; }
.view b:nth-of-type(2) { right: -9px; top: -9px; border-left: 0; border-bottom: 0; border-top-right-radius: 12px; }
.view b:nth-of-type(3) { left: -9px; bottom: -9px; border-right: 0; border-top: 0; border-bottom-left-radius: 12px; }
.view b:nth-of-type(4) { right: -9px; bottom: -9px; border-left: 0; border-top: 0; border-bottom-right-radius: 12px; }
.link { position: absolute; left: 50%; top: 446px; transform: translateX(-50%); padding: 9px 18px; border-radius: 20px;
  background: #ffd60a; color: #111; font-size: 15px; font-weight: 600; visibility: hidden; white-space: nowrap; }
.seen .link { visibility: visible; }
.shutter { position: absolute; left: 50%; bottom: 46px; width: 64px; height: 64px; margin-left: -32px; border-radius: 50%;
  background: #fff; border: 4px solid #1b1b22; box-shadow: 0 0 0 4px #fff; }
`,
  html: `<div class="phone"><div class="island"></div><div class="page"><iframe id="phone"></iframe></div>
  <div class="camera" id="camera"><div class="view"><canvas id="copy" width="444" height="444"></canvas><b></b><b></b><b></b><b></b></div>
    <div class="link">Open 192.168.1.23</div><div class="shutter"></div></div></div>`,
  js: `const input = (kind, name, bits) => ({ kind, name, available: true, health: "good", problem: null,
  rate: kind === "camera" ? 30 : kind === "microphone" ? 48000 : null, bits_per_second: bits });
const now = { phase: "idle", take: 0, last: null };
const later = (ms, work) => mac().setTimeout(work, ms);
const invoke = (command) => mac().__TAURI__.core.invoke(command);
/** The Mac's side of the phone's requests, as in app/src/remote.rs. */
window.answer = async (path) => {
  if (path === "/api/start") {
    now.phase = "starting";
    mac().mockEmit("remote", { kind: "starting" });
    later(500, async () => {
      await invoke("start_recording");
      Object.assign(now, { phase: "recording", take: 1 });
      mac().mockEmit("remote", { kind: "recording" });
    });
  } else if (path === "/api/stop") {
    now.phase = "finishing";
    mac().mockEmit("remote", { kind: "finishing" });
    later(700, async () => {
      const report = await invoke("stop_recording");
      Object.assign(now, { phase: "idle", last: { started: true, duration_ms: report.duration_ms, files: 5, failed: 0, lossy: false, error: null } });
      mac().mockEmit("remote", { kind: "saved", report });
    });
  } else {
    mac().mockPhone = true;
    const status = await invoke("status");
    const inputs = [input("camera", "Host", 24e6), input("camera", "Guest", 22e6), input("microphone", "Host", 1536e3),
      input("microphone", "Guest", 1536e3), input("screen", "Slides", 11e6)];
    return { status: 200, body: { ...now, profile: "Podcast", inputs, elapsed_ms: status.recording ? status.elapsed_ms : null } };
  }
  return { status: 202, body: null };
};
/** What the phone's camera sees. */
window.look = () => {
  const code = mac().document.getElementById("remote-code");
  const ctx = $("copy").getContext("2d");
  ctx.fillStyle = "#f6f6f7";
  ctx.fillRect(0, 0, 444, 444);
  if (code.width && code.offsetParent) ctx.drawImage(code, 0, 0, 444, 444);
};
`,
  // In the phone's page: ask the page around it instead of a server.
  init: `if (location.pathname.startsWith("/phone/")) window.fetch = async (path) => {
  const { status, body } = await parent.answer(path);
  return new Response(body && JSON.stringify(body), { status });
};`,
  async play({ page, mac, phone, step, film, touch, lift, tap }) {
    for (let i = 0; i < 20; i++) await step(100); // devices open
    await mac.locator("#remote-button").click();
    await film(2400); // the code forms
    await page.evaluate(() => document.getElementById("camera").classList.add("seen"));
    await film(800);
    await tap(page.locator(".link"), async () => {
      await page.evaluate(() => { document.getElementById("phone").src = "/phone/index.html#key"; });
      await phone.locator("#button").waitFor();
      await page.evaluate(() => { document.getElementById("camera").style.display = "none"; });
    });
    await film(2000); // connected: the code turns green
    await tap(phone.locator("#button"));
    await film(4000); // recording
    await touch(phone.locator("#button"));
    await page.mouse.down();
    await film(1650); // hold to stop
    await page.mouse.up();
    await lift();
    await film(4000); // saved
    await phone.locator("#panel", { hasText: "5 files on your Mac" }).waitFor({ timeout: 1000 });
    await mac.getByText("Recording saved").waitFor({ timeout: 1000 });
  },
};

// A recording, and the folder of files it makes.
SCENES.recording = {
  width: 1180, height: 848, colors: 256,
  mac: { style: "left:44px;top:44px;width:660px;height:760px", options: "podcast&hero&dark&fast=6" },
  css: `
.folder { background: #232326; color: #f2f2f4; }
.folder h2 { margin: 0; padding: 19px 0 17px 92px; font-size: 15px; line-height: 20px; border-bottom: 1px solid #36363b; }
.files { display: grid; grid-template-columns: 1fr 1fr; gap: 20px 18px; padding: 22px; }
.file { text-align: center; font-size: 13px; visibility: hidden; }
.file.there { visibility: visible; animation: arrive .3s ease-out; }
@keyframes arrive { from { transform: scale(.8); opacity: 0; } }
.pic { height: 104px; margin-bottom: 8px; border-radius: 8px; overflow: hidden; background: #303036;
  display: flex; align-items: center; justify-content: center; gap: 3px; }
.pic img { width: 100%; height: 100%; object-fit: cover; display: block; }
.pic b { width: 4px; border-radius: 2px; background: #32d74b; }
.pic pre { margin: 0; font: 11px/1.5 ui-monospace, Menlo, monospace; text-align: left; color: #b9b9c2; }`,
  html: `<div class="window folder" style="left:740px;top:162px;width:396px;height:524px">
  <i></i><h2 id="folder">Podcast</h2><div class="files" id="files"></div></div>
<script src="/mac/scenes.js"></script>`,
  js: `
const video = (kind, label) => '<img src="' + previewScene({ kind, label, app: null }) + '">';
const sound = (seed) => Array.from({ length: 19 }, (_, i) =>
  '<b style="height:' + Math.round(10 + 58 * Math.abs(Math.sin(i * 1.7 + seed) * Math.sin(i * 0.45 + seed))) + 'px"></b>').join("");
$("files").innerHTML = [
  ["cam0-host.mov", video("camera", "cam0")], ["cam1-guest.mov", video("camera", "cam1")],
  ["mic0-host.wav", sound(1)], ["mic1-guest.wav", sound(2.4)],
  ["screen0-slides.mov", video("screen", "screen0")],
  ["session.json", '<pre>{ "tracks": [\\n  { "label": "cam0",\\n    "start_offset_ms":\\n      412.7 }, …</pre>'],
].map(([name, pic]) => '<div class="file"><div class="pic">' + pic + '</div>' + name + '</div>').join("");
window.arrive = (n) => { $("folder").textContent = "recording_1"; $("files").children[n].classList.add("there"); };`,
  async play({ page, mac, step, film, click, put, point }) {
    for (let i = 0; i < 20; i++) await step(100);
    await put([400, 560]);
    await film(1200);
    await click(mac.locator("#record"));
    await film(720);
    for (let n = 0; n < 5; n++) {
      await page.evaluate((i) => window.arrive(i), n);
      await film(160);
    }
    await point(mac.locator("#record"), [1.6, -0.4]);
    await film(6400);
    await click(mac.locator("#record"));
    await film(400);
    await page.evaluate(() => window.arrive(5));
    await film(3600);
    await mac.getByText("Recording saved").waitFor({ timeout: 1000 });
  },
};

// Picking a display, a phone and an application.
SCENES["add-screen"] = {
  width: 780, height: 880, colors: 256,
  mac: { style: "left:40px;top:40px;width:700px;height:800px", options: "podcast&phone" },
  async play({ mac, step, film, click, put }) {
    for (let i = 0; i < 20; i++) await step(100);
    const scroll = async (selector, to) => { // smoothly
      const box = mac.locator(selector);
      const from = await box.evaluate((e) => e.scrollTop);
      const end = Math.min(to, await box.evaluate((e) => e.scrollHeight - e.clientHeight));
      for (let k = 0.125; k <= 1; k += 0.125) {
        await box.evaluate((e, top) => { e.scrollTop = top; }, from + (end - from) * k * k * (3 - 2 * k));
        await film(FRAME_MS);
      }
    };
    const add = mac.locator("[data-action=add][data-kind=screen]");
    await add.scrollIntoViewIfNeeded();
    await put([380, 420]);
    await film(1000);
    await click(add);
    await film(1000);
    await click(mac.locator('[data-pick="fake-screen-1"]'));
    await film(480);
    await click(mac.locator('[data-pick="phone:fake"]'));
    await film(480);
    await scroll("#sheet-body", 400);
    await film(240);
    await click(mac.locator('[data-pick="app:com.apple.Safari"]'));
    await film(800);
    await click(mac.locator("#sheet-add"));
    await film(400);
    await mac.locator('[data-remove="app:com.apple.Safari"]').scrollIntoViewIfNeeded();
    await film(3200);
    await mac.getByText("7 sources").waitFor({ timeout: 1000 });
  },
};

// Choosing a video size, and the application's window following.
SCENES["window-size"] = {
  width: 1200, height: 700, colors: 256,
  mac: { style: "left:36px;top:40px;width:580px;height:620px", options: "sizes=own" },
  css: `
#safari { position: absolute; left: 908px; top: 350px; transform: translate(-50%, -50%); border-radius: 10px; overflow: hidden;
  width: 500px; height: 312px; background: #fff; transition: width .5s ease-in-out, height .5s ease-in-out; }
#safari img { width: 100%; height: 100%; object-fit: cover; object-position: left top; display: block; }
#menu { position: absolute; z-index: 5; display: none; padding: 5px; border-radius: 8px; background: #fbfbfc;
  border: 1px solid #c4c4ca; box-shadow: 0 8px 24px rgba(0,0,0,.25); font-size: 13px; color: #1c1c1f; }
#menu div { padding: 4px 14px 4px 24px; border-radius: 5px; position: relative; white-space: nowrap; }
#menu .on { background: #2b5cb8; color: #fff; }
#menu .now::before { content: "✓"; position: absolute; left: 8px; }`,
  html: `<div id="safari"><img id="page"></div><div id="menu"></div><script src="/mac/scenes.js"></script>`,
  js: `
/** The application's window, in the shape Tinybooth gives it. */
window.shape = (width, height) => {
  const scale = Math.min(520 / width, 580 / height);
  $("page").src = previewScene({ kind: "screen", label: "screen6", app: "Safari", size: { width, height } });
  Object.assign($("safari").style, { width: width * scale + "px", height: height * scale + "px" });
};
shape(3200, 2000);
/** The menu of a <select>, which macOS draws and a page can't be filmed with. */
window.menu = (box, select) => {
  const { options, selectedIndex } = select;
  $("menu").innerHTML = [...options].map((o, i) => '<div class="' + (i === selectedIndex ? "now" : "") + '">' + o.text + '</div>').join("");
  Object.assign($("menu").style, { display: "block", left: box.x - 12 + "px", top: box.y - 4 - 24 * selectedIndex + "px" });
};
document.addEventListener("mousemove", (e) => {
  for (const row of $("menu").children) row.classList.toggle("on", row.contains(e.target));
});`,
  async play({ page, mac, step, film, point, put }) {
    for (let i = 0; i < 20; i++) await step(100);
    const picker = mac.locator("[data-size]");
    const choose = async (width, height) => {
      await point(picker);
      await film(160);
      const box = await picker.boundingBox();
      const { options, selectedIndex } = await picker.evaluate((s) => ({ options: [...s.options].map((o) => ({ text: o.text })), selectedIndex: s.selectedIndex }));
      await page.evaluate(([b, s]) => window.menu(b, s), [box, { options, selectedIndex }]);
      await film(480);
      await point(page.locator("#menu div", { hasText: `${width}×${height}` }));
      await film(320);
      await page.evaluate(() => { document.getElementById("menu").style.display = "none"; });
      await picker.selectOption(`${width}x${height}`);
      await film(240);
      await page.evaluate(([w, h]) => window.shape(w, h), [width, height]);
      await point(mac.locator("#dock-sub"), [1.1, -0.6]);
      await film(1840);
      await mac.getByText(`${width}×${height} · up to`).waitFor({ timeout: 1000 });
    };
    await put([420, 300]);
    await film(1200);
    await choose(1920, 1080);
    await choose(1080, 1080);
    await choose(1080, 1920);
    await film(800);
  },
};

// ----------------------------------------------------------------- filming --

const names = process.argv.length > 2 ? process.argv.slice(2) : Object.keys(SCENES);
for (const name of names) if (!SCENES[name]) throw new Error(`no scene "${name}": ${Object.keys(SCENES).join(", ")}`);

execFileSync(join(root, "tools/preview-ui.sh"));
const work = mkdtempSync(join(tmpdir(), "readme-gifs-"));
const browser = await chromium.launch({ channel: "chrome" });
try {
  await Promise.all(names.map(async (name) => {
    const scene = SCENES[name];
    const set = await open(browser, name, scene, work);
    await scene.play(set);
    const file = join(out, `${name}.gif`);
    await promisify(execFile)("ffmpeg", ["-v", "error", "-y", "-framerate", String(1000 / FRAME_MS), "-i", join(work, `${name}-%04d.png`),
      "-vf", `split[a][b];[a]palettegen=max_colors=${scene.colors}:stats_mode=full[p];[b][p]paletteuse=dither=none:diff_mode=rectangle`,
      "-loop", "0", file]);
    console.log(`${file}: ${set.frames()} frames, ${(statSync(file).size / 1e6).toFixed(1)} MB`);
  }));
} finally {
  await browser.close();
  rmSync(work, { recursive: true });
}
