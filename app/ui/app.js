// Tinybooth window logic. Plain JavaScript, no build step.
//
// Talks to Rust through `invoke(command, args)`; see app/src/main.rs for the
// list of commands.
//
// Profiles. Everything you set up (which inputs are on, what they're called,
// where recordings go) belongs to the current *profile*, which Rust saves to
// disk; the CLI can use the same profiles. `state.profile` is the latest copy
// Rust sent back. Every change goes through Rust, which returns the updated
// profile, and is queued so changes happen in order (`queue`).
//
// Live view. Switching an input on opens the device right away
// (`select_devices`), so the window shows its health light, data rate, level
// meter (mics) and a small preview (cameras). `status` is polled a few times
// a second; preview images are only fetched when a new one is available.

"use strict";

const tauri = window.__TAURI__;
const invoke = tauri.core.invoke;

const KINDS = [
  { kind: "camera", title: "Cameras", add: "Add Camera", none: "No cameras added" },
  { kind: "microphone", title: "Microphones", add: "Add Microphone", none: "No microphones added" },
  { kind: "screen", title: "Screens", add: "Add Screen", none: "No screens added" },
];

const POLL_MS = 125;
// Sparklines: one point every half second, the last minute.
const SPARK_EVERY_MS = 500;
const SPARK_POINTS = 120;

const HEALTH_TITLES = {
  good: "Healthy: all data is arriving",
  struggling: "Struggling: data is arriving slowly or late",
  dropping: "Dropping: data was lost in the last few seconds",
  unknown: "Starting…",
};

const state = {
  devices: [],
  profile: null, // { name, folder, inputs: [{kind, device_id, device_name, name, on, connected}], all }
  previews: load("previews", true),
  recording: false,
  busy: false,
  lastDir: null,
  lastReport: null,
  poll: null,
  polling: false,
  // Profile changes and device switching run one at a time, in order.
  chain: Promise.resolve(),
  pending: 0,
  // Which input is being renamed (device id), if any.
  editing: null,
  // Latest per-device status and preview, so re-rendering doesn't flicker.
  tracks: {},
  previewSeq: {},
  previewUrl: {},
  previewLoading: new Set(),
  // While recording: recent data rate and health per device, for the
  // sparklines. id -> [{ at, bits, level }], oldest first.
  history: {},
  // macOS permission per kind: "granted", "denied", "not_determined", "restricted".
  permissions: {},
};

const $ = (id) => document.getElementById(id);

// Small line icons for the section headings.
const KIND_ICONS = {
  camera: `<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.5" y="4" width="9" height="8" rx="1.5"/><path d="M10.5 7l4-2v6l-4-2"/></svg>`,
  microphone: `<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="5.5" y="1.5" width="5" height="8.5" rx="2.5"/><path d="M3 8a5 5 0 0 0 10 0M8 13v1.5"/></svg>`,
  screen: `<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.5" y="2.5" width="13" height="9" rx="1.5"/><path d="M5.5 14.5h5M8 11.5v3"/></svg>`,
};

// ---------------------------------------------------------------- storage --

function load(key, fallback) {
  try {
    const raw = localStorage.getItem("tinybooth." + key);
    return raw === null ? fallback : JSON.parse(raw);
  } catch {
    return fallback;
  }
}

function save(key, value) {
  try {
    localStorage.setItem("tinybooth." + key, JSON.stringify(value));
  } catch {
    /* storage unavailable: settings just won't be remembered */
  }
}

// ------------------------------------------------------------- appearance --

// Until the switch is clicked the app follows the Mac's light/dark setting;
// after that it stays as chosen ("light" or "dark").
const macDark = window.matchMedia("(prefers-color-scheme: dark)");

function applyTheme(choice) {
  if (choice === "light" || choice === "dark") document.documentElement.dataset.theme = choice;
  else delete document.documentElement.dataset.theme;
  const dark = choice === "dark" || (choice !== "light" && macDark.matches);
  const toggle = $("theme");
  toggle.setAttribute("aria-checked", String(dark));
  toggle.title = dark ? "Switch to light mode" : "Switch to dark mode";
  // The window itself too (its edges and title bar); null = follow the Mac.
  tauri?.window?.getCurrentWindow?.().setTheme(choice === "light" || choice === "dark" ? choice : null).catch(() => {});
}

function toggleTheme() {
  const next = $("theme").getAttribute("aria-checked") === "true" ? "light" : "dark";
  save("theme", next);
  applyTheme(next);
}

// ---------------------------------------------------------------- helpers --

function escapeHtml(text) {
  return String(text ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  })[c]);
}

function clock(ms) {
  const s = Math.floor(ms / 1000);
  const pad = (n) => String(n).padStart(2, "0");
  return `${pad(Math.floor(s / 3600))}:${pad(Math.floor(s / 60) % 60)}:${pad(s % 60)}`;
}

// ------------------------------------------------------------------ timer --

// The header timer, 00:00:00. Status polls only come a few times a second,
// so while recording it counts on from the latest elapsed time the recorder
// reported (never going backwards); the seconds tick over on time.
const timer = { ms: 0, at: 0, shown: 0, frame: 0 };

function showTimer(ms) {
  timer.shown = ms;
  const text = clock(ms);
  if ($("timer").textContent !== text) $("timer").textContent = text;
}

function startTimer() {
  Object.assign(timer, { ms: 0, at: performance.now() });
  showTimer(0);
  cancelAnimationFrame(timer.frame);
  const tick = () => {
    if (!state.recording) return;
    showTimer(Math.max(timer.shown, timer.ms + performance.now() - timer.at));
    timer.frame = requestAnimationFrame(tick);
  };
  timer.frame = requestAnimationFrame(tick);
}

/// The recorder's own elapsed time: count on from there.
function syncTimer(ms) {
  Object.assign(timer, { ms, at: performance.now() });
}

/// Back to zero once recording stops (the "Saved" note gives the length).
function stopTimer() {
  cancelAnimationFrame(timer.frame);
  showTimer(0);
}

function tildePath(path) {
  return path.replace(/^\/Users\/[^/]+/, "~").replace(/^\/home\/[^/]+/, "~");
}

function plural(n, word) {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function capitalize(text) {
  const s = String(text ?? "");
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function formatBits(bps) {
  if (bps >= 1e6) return `${(bps / 1e6).toFixed(1)} Mb/s`;
  return `${Math.round(bps / 1e3)} kb/s`;
}

function showError(message) {
  // Rust error messages start lowercase; capitalize for display.
  $("banner-text").textContent = capitalize(message);
  $("banner").hidden = false;
}

function hideError() {
  $("banner").hidden = true;
}

/** Run `work` after every earlier queued change; errors go to the banner. */
function queue(work) {
  state.pending += 1;
  state.chain = state.chain.then(async () => {
    try {
      await work();
    } catch (e) {
      showError(e);
    } finally {
      state.pending -= 1;
    }
  });
  return state.chain;
}

// ---------------------------------------------------------------- profile --

/** The profile input for a connected device, if the profile has one. */
function inputFor(device) {
  return state.profile?.inputs.find((i) => i.connected === device.id);
}

function isOn(device) {
  return !!inputFor(device)?.on;
}

/** The user's name for a device, or "". */
function nameOf(device) {
  return inputFor(device)?.name || "";
}

function selectedDevices() {
  return state.devices.filter(isOn);
}

/** Profile inputs whose device isn't connected. */
function missingInputs(kind) {
  return (state.profile?.inputs || []).filter((i) => !i.connected && (!kind || i.kind === kind));
}

/** Take a profile Rust sent back, redraw, and open/close devices to match. */
function applyProfile(view) {
  const before = new Set(selectedDevices().map((d) => d.id));
  state.profile = view;
  for (const id of before) {
    if (!state.devices.some((d) => d.id === id && isOn(d))) forgetLive(id);
  }
  renderProfile();
  render();
  syncSelection();
}

/** Ask Rust to change the profile with `command`, then apply the result. */
function changeProfile(command, args) {
  return queue(async () => applyProfile(await invoke(command, args)));
}

function renderProfile() {
  if (!state.profile) return;
  $("profile-name").textContent = state.profile.name;
  $("folder-path").textContent = tildePath(state.profile.folder);
  $("folder").title = state.profile.folder;
}

// Open the switched-on devices (for preview + health) and close the others.
function syncSelection() {
  const ids = selectedDevices().map((d) => d.id);
  queue(async () => {
    const problems = await invoke("select_devices", { ids });
    if (problems.length) showError(problems.join("\n"));
  });
  ensurePolling();
}

function forgetLive(id) {
  delete state.tracks[id];
  delete state.previewUrl[id];
  delete state.previewSeq[id];
}

// One-time move of settings from before profiles existed (kept in localStorage).
async function migrateOldSettings() {
  const selected = load("selected", null);
  const folder = load("folder", null);
  if (!selected && !folder) return;
  const profile = state.profile;
  if (profile.inputs.length === 0 && profile.all.length === 1) {
    for (const id of selected || []) {
      if (state.devices.some((d) => d.id === id)) {
        state.profile = await invoke("set_input", { id, on: true });
      }
    }
    if (folder) state.profile = await invoke("set_folder", { folder });
  }
  try {
    localStorage.removeItem("tinybooth.selected");
    localStorage.removeItem("tinybooth.folder");
  } catch {
    /* ignore */
  }
}

// ------------------------------------------------------------ profile menu --

function openMenu() {
  if (state.recording || state.busy) return;
  const list = $("profile-list");
  list.innerHTML = state.profile.all.map((name) => {
    const current = name === state.profile.name;
    return `<button role="menuitemradio" aria-checked="${current}" data-profile="${escapeHtml(name)}">
        <span class="check">${current ? "✓" : ""}</span>${escapeHtml(name)}</button>`;
  }).join("");
  const menu = $("profile-menu");
  const anchor = $("profile-button").getBoundingClientRect();
  menu.style.top = `${anchor.bottom + 6}px`;
  menu.style.left = `${anchor.left}px`;
  menu.hidden = false;
  $("profile-button").setAttribute("aria-expanded", "true");
}

function closeMenu() {
  $("profile-menu").hidden = true;
  $("profile-button").setAttribute("aria-expanded", "false");
}

async function onMenu(event) {
  const item = event.target.closest("button");
  if (!item) return;
  closeMenu();
  const current = state.profile.name;
  if (item.dataset.profile) {
    if (item.dataset.profile !== current) switchTo(item.dataset.profile);
    return;
  }
  switch (item.dataset.menu) {
    case "new": {
      const name = await ask({ title: "New profile", placeholder: "e.g. Podcast", ok: "Create" });
      if (name) await changeProfile("create_profile", { name, duplicate: false });
      break;
    }
    case "duplicate": {
      const name = await ask({ title: `Duplicate “${current}”`, value: `${current} copy`, ok: "Duplicate" });
      if (name) await changeProfile("create_profile", { name, duplicate: true });
      break;
    }
    case "rename": {
      const name = await ask({ title: "Rename profile", value: current, ok: "Rename" });
      if (name && name !== current) await changeProfile("rename_profile", { name });
      break;
    }
    case "delete": {
      const yes = await ask({
        title: `Delete “${current}”?`,
        text: "Its inputs, names and folder setting are removed. Recordings already made are not touched.",
        ok: "Delete",
        danger: true,
        input: false,
      });
      if (yes) await changeProfile("delete_profile", {});
      break;
    }
  }
}

function switchTo(name) {
  // Clear live state first: the new profile may use different devices.
  state.tracks = {};
  state.previewUrl = {};
  state.previewSeq = {};
  return changeProfile("switch_profile", { name });
}

// ------------------------------------------------------------------ dialog --

/**
 * Show the small dialog. Resolves to the typed text (trimmed), `true` for a
 * confirmation without a text field, or `null` if cancelled.
 */
function ask({ title, text = "", value = "", placeholder = "", ok = "OK", danger = false, input = true }) {
  return new Promise((resolve) => {
    const dialog = $("dialog");
    const field = $("dialog-input");
    $("dialog-title").textContent = title;
    $("dialog-text").textContent = text;
    $("dialog-text").hidden = !text;
    field.hidden = !input;
    field.value = value;
    field.placeholder = placeholder;
    $("dialog-ok").textContent = ok;
    $("dialog-ok").classList.toggle("danger", danger);
    dialog.hidden = false;
    // For destructive questions, start on Cancel so Enter can't destroy anything by accident.
    (input ? field : danger ? $("dialog-cancel") : $("dialog-ok")).focus();
    if (input) field.select();

    const finish = (result) => {
      dialog.hidden = true;
      $("dialog-form").removeEventListener("submit", onSubmit);
      $("dialog-cancel").removeEventListener("click", onCancel);
      dialog.removeEventListener("keydown", onKey);
      resolve(result);
    };
    const onSubmit = (e) => {
      e.preventDefault();
      if (!input) return finish(true);
      const name = field.value.trim();
      if (name) finish(name);
      else field.focus();
    };
    const onCancel = () => finish(null);
    const onKey = (e) => {
      if (e.key === "Escape") finish(null);
    };
    $("dialog-form").addEventListener("submit", onSubmit);
    $("dialog-cancel").addEventListener("click", onCancel);
    dialog.addEventListener("keydown", onKey);
  });
}

// ---------------------------------------------------------------- devices --

// Devices are looked for again when the window comes to the front (say,
// back from System Settings) and every few seconds while idle, so a camera
// or microphone plugged in shows up by itself.
const DEVICE_CHECK_EVERY_MS = 3000;
let checkingDevices = false;

async function refreshDevices() {
  if (state.recording || state.busy || checkingDevices) return;
  checkingDevices = true;
  try {
    const devices = await invoke("list_devices");
    // Coming back from System Settings: the permissions may have changed too.
    const permissions = await invoke("permissions");
    const changed = JSON.stringify(devices) !== JSON.stringify(state.devices)
      || JSON.stringify(permissions) !== JSON.stringify(state.permissions);
    if (!changed || state.recording) return;
    state.devices = devices;
    state.permissions = permissions;
    // Which inputs are connected may have changed: ask for the profile again.
    await queue(async () => applyProfile(await invoke("profiles_state")));
  } catch {
    /* tried again shortly */
  } finally {
    checkingDevices = false;
  }
}

/// The periodic check, skipped while it would get in the way: recording,
/// typing a name, or a menu or dialog open (redrawing would close them).
function checkDevicesNow() {
  const inTheWay = document.hidden
    || document.querySelector(".name-edit")
    || !$("add-menu").hidden || !$("profile-menu").hidden
    || !$("dialog").hidden || !$("screen-sheet").hidden;
  if (!inTheWay) refreshDevices();
}

// "30 fps · 8.1 Mb/s · 2 drops" — what a switched-on device is doing.
function describeHealth(device, track) {
  if (!track) return state.pending ? "Opening…" : "Couldn't open";
  const h = track.health;
  const parts = [];
  if (h.reason) parts.push(capitalize(h.reason));
  else if (h.rate != null && device.kind === "camera") parts.push(`${Math.round(h.rate)} fps`);
  else if (h.rate != null && device.kind === "microphone") parts.push(`${(h.rate / 1000).toFixed(1)} kHz`);
  else if (h.max_rate != null && h.level !== "unknown") {
    // Screens have no steady rate: a new frame only comes when something changes.
    if (!h.bits_per_second && device.detail) parts.push(device.detail);
    parts.push(`up to ${Math.round(h.max_rate)} fps`);
  }
  if (h.bits_per_second) parts.push(formatBits(h.bits_per_second).replace(" ", "\u00a0")); // kept on one line
  if (h.dropouts) parts.push(plural(h.dropouts, "drop"));
  if (parts.length === 0) parts.push(h.level === "unknown" ? "Starting…" : (device.detail || "Ready"));
  return parts.join(" · ");
}

// Sparklines ------------------------------------------------------------
// A thin line per input while recording: its data rate over the last
// minute, colored like the health light (green / yellow / red) at each
// moment, so a dropout stays visible as a red dip after the light recovers.

function recordHistory(tracks) {
  const now = performance.now();
  for (const track of tracks) {
    const points = (state.history[track.id] ||= []);
    const last = points[points.length - 1];
    if (last && now - last.at < SPARK_EVERY_MS) continue;
    points.push({ at: now, bits: track.health.bits_per_second || 0, level: track.health.level });
    if (points.length > SPARK_POINTS) points.shift();
  }
}

function sparkHtml(device) {
  if (!state.recording) return "";
  return `<canvas class="spark" data-spark="${escapeHtml(device.id)}" aria-hidden="true"></canvas>`;
}

function drawSpark(id) {
  const canvas = document.querySelector(`[data-spark="${CSS.escape(id)}"]`);
  if (!canvas) return;
  const points = state.history[id] || [];
  const ratio = window.devicePixelRatio || 1;
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  if (canvas.width !== Math.round(width * ratio)) {
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
  }
  const ctx = canvas.getContext("2d");
  ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
  ctx.clearRect(0, 0, width, height);
  if (points.length < 2) return;

  // Newest point on the right; the line grows in from the right edge.
  const step = width / (SPARK_POINTS - 1);
  const x0 = width - (points.length - 1) * step;
  const top = Math.max(...points.map((p) => p.bits)) * 1.15 || 1;
  const pad = 1.5; // keep the line inside the box
  const y = (bits) => pad + (height - 2 * pad) * (1 - bits / top);
  const style = getComputedStyle(document.documentElement);
  const colors = {
    good: style.getPropertyValue("--ok"),
    struggling: style.getPropertyValue("--warn"),
    dropping: style.getPropertyValue("--accent"),
    unknown: style.getPropertyValue("--muted"),
  };
  ctx.lineWidth = 1.25;
  ctx.lineJoin = "round";
  ctx.lineCap = "round";
  for (let i = 1; i < points.length; i++) {
    ctx.strokeStyle = colors[points[i].level] || colors.unknown;
    ctx.beginPath();
    ctx.moveTo(x0 + (i - 1) * step, y(points[i - 1].bits));
    ctx.lineTo(x0 + i * step, y(points[i].bits));
    ctx.stroke();
  }
}

function healthLevel(track) {
  if (!track) return state.pending ? "unknown" : "dropping";
  return track.health.level;
}

const PENCIL = `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M10.5 3.5l2 2M3 13l1-3.5 7-7 2 2-7 7z" /></svg>`;

function nameHtml(device) {
  const name = nameOf(device);
  if (state.editing === device.id) {
    return `<input class="name-edit" data-name-for="${escapeHtml(device.id)}" value="${escapeHtml(name)}"
              placeholder="${escapeHtml(device.name)}" maxlength="60" spellcheck="false" aria-label="Name for ${escapeHtml(device.name)}">`;
  }
  const main = name
    ? `<span class="input-name">${escapeHtml(name)}</span><span class="device-name">${escapeHtml(device.name)}</span>`
    : `<span class="input-name">${escapeHtml(device.name)}</span>`;
  return `${main}<button class="rename" data-rename="${escapeHtml(device.id)}" title="Name this input (used in file names)"
            aria-label="Rename ${escapeHtml(device.name)}">${PENCIL}</button>`;
}

function deviceRow(d) {
  const on = isOn(d);
  const meter = d.kind === "microphone"
    ? `<div class="meter"><div class="meter-fill" data-meter="${escapeHtml(d.id)}"></div></div>`
    : "";
  const detail = on
    ? `<span class="health" data-health="${escapeHtml(d.id)}">
         <span class="dot ${healthLevel(state.tracks[d.id])}"></span>
         <span class="health-text">${escapeHtml(describeHealth(d, state.tracks[d.id]))}</span>
         ${sparkHtml(d)}
       </span>`
    : escapeHtml(offDetail(d));
  const url = state.previewUrl[d.id];
  // Previews are a few images a second (screens: one), not the full frame
  // rate being recorded; the note under each says so.
  const preview = on && (d.kind === "camera" || d.kind === "screen") && state.previews
    ? `<figure class="preview-box">
         <div class="preview ${d.kind} ${url ? "" : "waiting"}"><img data-preview="${escapeHtml(d.id)}" alt="" ${url ? `src="${url}"` : ""}></div>
         <figcaption class="preview-note" title="The preview updates less often than the recording. The file has the full frame rate.">Preview · lower frame rate</figcaption>
       </figure>`
    : "";
  // Only the switch turns a device on or off; the rest of the row is inert.
  return `
    <div class="row ${on ? "on" : "off"}">
      <label class="toggle" title="${on ? "Switch off" : "Switch on"}">
        <input type="checkbox" data-id="${escapeHtml(d.id)}" ${on ? "checked" : ""}
               aria-label="Record ${escapeHtml(nameOf(d) || d.name)}">
        <span class="switch"></span>
      </label>
      <span class="live-dot"></span>
      <span class="row-text">
        <div class="row-name">${nameHtml(d)}</div>
        <div class="row-detail">${detail}</div>
        ${on ? savePathHtml(d) : ""}
        ${permissionLine(d)}
        ${on ? modePicker(d) : ""}
        ${on ? audioCheck(d) : ""}
      </span>
      ${preview}
      ${meter}
      <button class="remove" data-remove="${escapeHtml(d.id)}" data-kind="${d.kind}"
              title="Remove from this profile" aria-label="Remove ${escapeHtml(nameOf(d) || d.name)}">
        <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3 3l6 6M9 3l-6 6" /></svg>
      </button>
      <span class="tag">${escapeHtml(d.label)}</span>
    </div>`;
}

// Where a switched-on input's file goes. Each recording gets a new folder
// named by its date and time: "…" until recording, then the real one.
function savePath(d) {
  const file = inputFor(d)?.file;
  if (!file || !state.profile) return "";
  const folder = state.recording && state.recordingDir ? state.recordingDir : `${state.profile.folder}/…`;
  return `${tildePath(folder)}/${file}`;
}

/// A path that only wraps between folders, never inside a name.
function pathHtml(path) {
  return path.split("/").map((part, i, all) => `<span>${escapeHtml(part)}${i < all.length - 1 ? "/" : ""}</span>`).join("<wbr>");
}

function savePathHtml(d) {
  const path = savePath(d);
  if (!path) return "";
  return `<div class="save-path" data-save-path="${escapeHtml(d.id)}"
       title="Each recording gets its own folder, named by date and time.">${pathHtml(path)}</div>`;
}

// Inputs macOS hasn't given access to yet: a button to ask (or to open the
// right page of System Settings if the answer was no).
function permissionLine(device) {
  const perm = state.permissions[device.kind];
  if (!perm || perm === "granted" || state.recording) return "";
  const what = { camera: "cameras", microphone: "microphones", screen: "the screen" }[device.kind];
  const note = device.kind === "screen" ? " Restart Tinybooth after allowing it." : "";
  return `
    <div class="permission" title="macOS hasn't allowed Tinybooth to use ${what}.${note}">
      <span>No permission</span>
      <button class="allow" data-allow="${device.kind}">Allow access…</button>
    </div>`;
}

async function allowAccess(kind) {
  try {
    state.permissions[kind] = await invoke("allow_access", { kind });
    if (state.permissions[kind] === "granted") {
      render();
      syncSelection();
    } else {
      const restart = kind === "screen" ? " Then quit and reopen Tinybooth." : "";
      $("dock-sub").textContent = `Allow Tinybooth in System Settings.${restart}`;
    }
  } catch (e) {
    showError(e);
  }
}

// Cameras: resolution and frame rate, as two small pickers. "Auto" lets
// Tinybooth choose (1080p if the camera can). Frame rates follow the chosen
// resolution.
const ASPECTS = [[16, 9], [4, 3], [3, 2], [1, 1], [9, 16], [3, 4], [2, 3], [21, 9]];

function aspectName(width, height) {
  const ratio = width / height;
  const near = ASPECTS.find(([w, h]) => Math.abs(ratio / (w / h) - 1) < 0.025);
  return near ? `${near[0]}:${near[1]}` : "";
}

/** Distinct resolutions a camera offers, biggest first. */
function resolutions(device) {
  const seen = new Map();
  for (const m of device.modes || []) {
    const key = `${m.width}x${m.height}`;
    if (!seen.has(key)) seen.set(key, { width: m.width, height: m.height });
  }
  return [...seen.values()];
}

function ratesFor(device, width, height) {
  return (device.modes || [])
    .filter((m) => m.width === width && m.height === height)
    .map((m) => m.fps)
    .sort((a, b) => b - a);
}

function modePicker(device) {
  if (device.kind !== "camera" || !(device.modes || []).length) return "";
  const mode = inputFor(device)?.mode || null;
  const id = escapeHtml(device.id);
  const disabled = state.recording ? "disabled" : "";
  const resOptions = resolutions(device).map(({ width, height }) => {
    const value = `${width}x${height}`;
    const aspect = aspectName(width, height);
    const selected = mode && mode.width === width && mode.height === height ? "selected" : "";
    return `<option value="${value}" ${selected}>${width}×${height}${aspect ? ` · ${aspect}` : ""}</option>`;
  }).join("");
  const fps = mode
    ? `<select class="mode-select" data-fps="${id}" aria-label="Frame rate" ${disabled}>
        ${ratesFor(device, mode.width, mode.height).map((r) =>
          `<option value="${r}" ${r === mode.fps ? "selected" : ""}>${r} fps</option>`).join("")}
      </select>`
    : "";
  return `
    <div class="mode-picker">
      <select class="mode-select" data-res="${id}" aria-label="Resolution" ${disabled}
              title="Resolution to record in">
        <option value="" ${mode ? "" : "selected"}>Auto resolution</option>
        ${resOptions}
      </select>
      ${fps}
    </div>`;
}

function setCameraMode(id, mode) {
  if (state.recording) return;
  const device = state.devices.find((d) => d.id === id);
  const existing = device && inputFor(device);
  if (existing) existing.mode = mode;
  forgetLive(id); // the camera re-opens in the new mode
  render();
  changeProfile("set_camera_mode", { id, mode });
}

function onModeChange(select) {
  const id = select.dataset.res || select.dataset.fps;
  const device = state.devices.find((d) => d.id === id);
  if (!device) return;
  const current = inputFor(device)?.mode || null;
  if (select.dataset.res !== undefined) {
    if (!select.value) return setCameraMode(id, null);
    const [width, height] = select.value.split("x").map(Number);
    // Keep the frame rate if this resolution has it, else 30, else the fastest.
    const rates = ratesFor(device, width, height);
    const fps = current && rates.includes(current.fps) ? current.fps
      : rates.includes(30) ? 30 : rates[0];
    return setCameraMode(id, { width, height, fps });
  }
  if (current) setCameraMode(id, { ...current, fps: Number(select.value) });
}

// Cameras with their own microphone: record its sound into the video file.
function audioCheck(device) {
  if (device.kind !== "camera" || !device.has_audio) return "";
  const audio = Boolean(inputFor(device)?.audio);
  return `
    <label class="audio-check">
      <input type="checkbox" data-audio="${escapeHtml(device.id)}" ${audio ? "checked" : ""}
             ${state.recording ? "disabled" : ""}>
      Record audio from this camera
    </label>`;
}

function missingRow(input) {
  const title = input.name
    ? `<span class="input-name">${escapeHtml(input.name)}</span><span class="device-name">${escapeHtml(input.device_name)}</span>`
    : `<span class="input-name">${escapeHtml(input.device_name)}</span>`;
  return `
    <div class="row missing ${input.on ? "on" : "off"}">
      <span class="switch" aria-hidden="true"></span>
      <span class="row-text">
        <div class="row-name">${title}</div>
        <div class="row-detail">Not connected${input.on ? " · plug it in to record it" : ""}</div>
      </span>
      <button class="link small" data-forget="${escapeHtml(input.device_id)}" data-kind="${input.kind}"
              title="Remove from this profile">Remove</button>
    </div>`;
}

function render() {
  const main = $("sources");
  // Keep what's being typed into a name field across a redraw.
  const typing = main.querySelector(".name-edit");
  const typed = typing ? { id: typing.dataset.nameFor, value: typing.value } : null;
  // Only the inputs added to this profile are listed; each section's "Add …"
  // button adds more. Every section shows (empty ones say so) except while
  // recording, when only the ones recording do.
  const added = state.devices.filter((d) => inputFor(d));
  // One "Hide previews" for all of them, in the header, while any camera or
  // screen is on.
  const previewsButton = $("previews-toggle");
  previewsButton.hidden = !added.some((d) => d.kind !== "microphone" && isOn(d));
  previewsButton.textContent = state.previews ? "Hide previews" : "Show previews";
  main.innerHTML = KINDS.map(({ kind, title, add, none }) => {
    const devices = added.filter((d) => d.kind === kind);
    const missing = missingInputs(kind);
    const anyOn = devices.some(isOn);
    const rows = devices.map(deviceRow).join("") + missing.map(missingRow).join("");
    return `
      <section class="group ${anyOn ? "" : "idle-only"}">
        <h2>
          <span class="group-title">${KIND_ICONS[kind]}<span>${title}</span></span>
          <span class="group-actions">${addButton(kind, add)}</span>
        </h2>
        ${rows ? `<div class="card">${rows}</div>` : `<div class="group-empty">${none}</div>`}
      </section>`;
  }).join("");
  const editor = main.querySelector(".name-edit");
  if (editor) {
    if (typed && typed.id === editor.dataset.nameFor) {
      editor.value = typed.value;
      editor.focus();
    } else {
      editor.focus();
      editor.select();
    }
  }
  updateDock();
  for (const id of Object.keys(state.history)) drawSpark(id);
}

function addButton(kind, label) {
  return `<button class="add-input" data-action="add" data-kind="${kind}" aria-haspopup="${kind === "screen" ? "dialog" : "menu"}">
      <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M6 2v8M2 6h8" /></svg>${label}</button>`;
}

/** Connected devices that aren't in this profile yet. */
/// What a switched-off row says under its name.
function offDetail(d) {
  if (d.window) return "Application window";
  if (d.app) return "Application, all windows";
  return d.detail || "";
}

// ------------------------------------------------- "Add screen capture" --

const sheet = {
  query: "",
  // Picked card ids (displays and apps), in the order picked.
  picked: [],
  // app card id -> the input to add: the app's (all windows) or one window's.
  windowOf: {},
  // id -> data URL of a still picture (null: none could be made).
  thumbs: {},
  // app id -> data URL of its icon (null: none). Kept between openings.
  icons: {},
  lastFocus: null,
};

function openScreenSheet() {
  if (state.recording || state.busy) return;
  closeAddMenu();
  Object.assign(sheet, { query: "", picked: [], windowOf: {}, thumbs: {}, lastFocus: document.activeElement });
  $("sheet-search").value = "";
  $("screen-sheet").hidden = false;
  renderSheet();
  $("sheet-search").focus();
  // Which apps and windows are open changes all the time: list them afresh.
  invoke("list_devices")
    .then((devices) => {
      state.devices = devices;
      if (!$("screen-sheet").hidden) renderSheet();
    })
    .catch(() => {});
}

function closeScreenSheet() {
  if ($("screen-sheet").hidden) return;
  $("screen-sheet").hidden = true;
  sheet.lastFocus?.focus?.();
}

/// The cards: displays, and applications (each once; windows are in its menu).
function sheetCards() {
  const screens = state.devices.filter((d) => d.kind === "screen");
  const q = sheet.query.trim().toLowerCase();
  const matches = (d) => !q || [d.name, d.detail, ...windowsOf(d).map((w) => w.window)]
    .some((t) => (t || "").toLowerCase().includes(q));
  return [
    screens.filter((d) => !d.app && matches(d)),
    screens.filter((d) => d.app && !d.window && matches(d)),
  ];
}

/// An application's titled windows.
function windowsOf(app) {
  if (!app.app || app.window) return [];
  const prefix = `${app.id.replace(/^app:/, "win:")}:`;
  return state.devices.filter((d) => d.kind === "screen" && d.window && d.id.startsWith(prefix));
}

function isAdded(id) {
  return state.profile?.inputs.some((i) => i.connected === id) ?? false;
}

function sheetCard(d) {
  const added = isAdded(d.id);
  const checked = sheet.picked.includes(d.id);
  const thumb = sheet.thumbs[d.id];
  const detail = (d.detail || "") + (added ? ", added" : "");
  // The app's own icon; its first letter until (or unless) that loads.
  const icon = sheet.icons[d.id];
  // Displays: a monitor.
  const letter = !d.app ? `<span class="sheet-letter sheet-display" aria-hidden="true">${KIND_ICONS.screen}</span>` : icon
    ? `<img class="sheet-icon" src="${icon}" alt="">`
    : `<span class="sheet-letter" data-icon-of="${escapeHtml(d.id)}" aria-hidden="true">${escapeHtml(d.name.trim()[0]?.toUpperCase() || "?")}</span>`;
  // A picked app with several windows: all of them, or just one?
  const windows = windowsOf(d);
  const choose = checked && windows.length > 1
    ? `<select class="sheet-window" data-window-of="${escapeHtml(d.id)}" aria-label="Which ${escapeHtml(d.name)} window to record">
         <option value="${escapeHtml(d.id)}">All windows</option>
         ${windows.map((w) => `<option value="${escapeHtml(w.id)}" ${sheet.windowOf[d.id] === w.id ? "selected" : ""} ${isAdded(w.id) ? "disabled" : ""}>${escapeHtml(w.window)}</option>`).join("")}
       </select>`
    : "";
  return `<div class="sheet-card-wrap">
      <button class="sheet-card" role="checkbox" aria-checked="${checked}" data-pick="${escapeHtml(d.id)}" ${added ? "disabled" : ""}>
        <span class="sheet-thumb ${thumb === undefined ? "waiting" : ""}">${thumb ? `<img src="${thumb}" alt="">` : ""}</span>
        <span class="sheet-card-foot">
          ${letter}
          <span class="sheet-card-text">
            <span class="sheet-card-name">${escapeHtml(d.name)}</span>
            <span class="sheet-card-detail">${escapeHtml(detail)}</span>
          </span>
          <span class="sheet-check" aria-hidden="true"><svg viewBox="0 0 10 10"><path d="M2 5.2l2 2 4-4.4" /></svg></span>
        </span>
      </button>
      ${choose}
    </div>`;
}

function renderSheet() {
  const [displays, apps] = sheetCards();
  const searching = sheet.query.trim() !== "";
  const body = $("sheet-body");
  const scroll = body.scrollTop;
  const section = (title, cards, empty) => `<section>
      <h3>${title}</h3>
      ${cards.length ? `<div class="sheet-grid">${cards.map(sheetCard).join("")}</div>` : `<p class="sheet-hint">${empty}</p>`}
    </section>`;
  const noApps = state.permissions.screen === "granted"
    ? "No applications with open windows."
    : "Allow Screen Recording to see open applications.";
  if (searching && !displays.length && !apps.length) {
    body.innerHTML = `<div class="sheet-note"><strong>No matches</strong><span>An app has to be open to show up here.</span></div>`;
  } else {
    body.innerHTML = (displays.length || !searching ? section("Displays", displays, "No displays found.") : "")
      + (apps.length || !searching ? section("Applications", apps, noApps) : "");
  }
  body.scrollTop = scroll;
  const n = sheet.picked.length;
  $("sheet-picked").textContent = n ? `${n} selected` : "Nothing selected";
  $("sheet-add").disabled = n === 0;
  $("sheet-add").textContent = n > 1 ? `Add ${n} sources` : "Add source";
  loadIcons(apps);
  loadThumbnails();
}

/// Fetch application icons (quick: no screenshots involved).
function loadIcons(apps) {
  for (const d of apps) {
    if (d.id in sheet.icons) continue;
    sheet.icons[d.id] = null;
    invoke("app_icon", { id: d.id }).then((url) => {
      if (!url) return;
      sheet.icons[d.id] = url;
      const tile = document.querySelector(`[data-icon-of="${CSS.escape(d.id)}"]`);
      if (tile) tile.outerHTML = `<img class="sheet-icon" src="${url}" alt="">`;
    }).catch(() => {});
  }
}

/// Fetch missing thumbnails, one at a time (each is a screenshot).
let thumbsLoading = false;
async function loadThumbnails() {
  if (thumbsLoading) return;
  thumbsLoading = true;
  try {
    for (;;) {
      if ($("screen-sheet").hidden) break;
      const next = sheetCards().flat().find((d) => !(d.id in sheet.thumbs));
      if (!next) break;
      const url = await invoke("screen_thumbnail", { id: next.id }).catch(() => null);
      sheet.thumbs[next.id] = url;
      const box = document.querySelector(`[data-pick="${CSS.escape(next.id)}"] .sheet-thumb`);
      if (box) {
        box.classList.remove("waiting");
        if (url) box.innerHTML = `<img src="${url}" alt="">`;
      }
    }
  } finally {
    thumbsLoading = false;
  }
}

function onSheetClick(event) {
  if (event.target === $("screen-sheet")) return closeScreenSheet();
  const card = event.target.closest("[data-pick]");
  if (!card || card.disabled) return;
  const id = card.dataset.pick;
  sheet.picked = sheet.picked.includes(id) ? sheet.picked.filter((x) => x !== id) : [...sheet.picked, id];
  renderSheet();
  document.querySelector(`[data-pick="${CSS.escape(id)}"]`)?.focus();
}

function onSheetChange(event) {
  const select = event.target.closest("[data-window-of]");
  if (select) sheet.windowOf[select.dataset.windowOf] = select.value;
}

function addPickedScreens() {
  const ids = sheet.picked.map((id) => sheet.windowOf[id] || id).filter((id) => !isAdded(id));
  closeScreenSheet();
  for (const id of ids) {
    const device = state.devices.find((d) => d.id === id);
    if (!device) continue;
    // Show it straight away (switched on); Rust's answer follows.
    state.profile.inputs.push({
      kind: device.kind, device_id: device.id, device_name: device.name,
      name: null, on: true, audio: false, connected: device.id,
    });
    changeProfile("add_input", { id: device.id });
  }
  render();
}

function addableDevices() {
  return state.devices.filter((d) => !inputFor(d));
}

function openAddMenu(anchorButton) {
  if (state.recording || state.busy) return;
  const menu = $("add-menu");
  // Only the devices of the button's kind.
  const kind = anchorButton.dataset.kind;
  const items = addableDevices().filter((d) => d.kind === kind).map((d) => `
      <button role="menuitem" data-add="${escapeHtml(d.id)}">
        <span class="menu-main">${escapeHtml(d.name)}</span>
        <span class="menu-detail">${escapeHtml(d.detail || "")}</span>
      </button>`).join("");
  const title = KINDS.find((k) => k.kind === kind).title.toLowerCase();
  menu.innerHTML = items || `<div class="menu-note">Every connected ${title.replace(/s$/, "")} is already added.</div>`;
  anchorButton.scrollIntoView({ block: "nearest" });
  menu.style.maxHeight = "";
  menu.hidden = false;
  // Below the button if it fits, else above; if neither fits, on the roomier
  // side, scrolling inside.
  const anchor = anchorButton.getBoundingClientRect();
  const gap = 6;
  const margin = 10;
  const below = window.innerHeight - anchor.bottom - gap - margin;
  const above = anchor.top - gap - margin;
  const height = menu.offsetHeight;
  const downwards = height <= below || (height > above && below >= above);
  const room = downwards ? below : above;
  if (height > room) menu.style.maxHeight = `${room}px`;
  const shown = Math.min(height, room);
  menu.style.top = `${downwards ? anchor.bottom + gap : anchor.top - gap - shown}px`;
  menu.style.left = `${Math.max(margin, Math.min(anchor.left, window.innerWidth - menu.offsetWidth - margin))}px`;
  anchorButton.setAttribute("aria-expanded", "true");
}

function closeAddMenu() {
  $("add-menu").hidden = true;
  document.querySelectorAll("[data-action=add]").forEach((b) => b.setAttribute("aria-expanded", "false"));
}

function onAddMenu(event) {
  const item = event.target.closest("[data-add]");
  if (!item) return;
  closeAddMenu();
  const device = state.devices.find((d) => d.id === item.dataset.add);
  if (!device) return;
  // Show it straight away (switched on); Rust's answer follows.
  state.profile.inputs.push({
    kind: device.kind, device_id: device.id, device_name: device.name,
    name: null, on: true, audio: false, connected: device.id,
  });
  render();
  changeProfile("add_input", { id: device.id });
}

function removeInput(kind, deviceId) {
  if (state.recording) return;
  const device = state.devices.find((d) => d.id === deviceId);
  if (device) forgetLive(device.id);
  changeProfile("forget_input", { kind, deviceId });
}

function onToggle(event) {
  const mode = event.target.closest("select[data-res], select[data-fps]");
  if (mode) return onModeChange(mode);
  const audio = event.target.closest("input[data-audio]");
  if (audio) return setCameraAudio(audio.dataset.audio, audio.checked);
  const input = event.target.closest("input[data-id]");
  if (!input || state.recording) return;
  const id = input.dataset.id;
  const on = input.checked;
  if (!on) forgetLive(id);
  // Show the change straight away; Rust's answer follows.
  const device = state.devices.find((d) => d.id === id);
  const existing = inputFor(device);
  if (existing) existing.on = on;
  else state.profile.inputs.push({ kind: device.kind, device_id: id, device_name: device.name, name: null, on, connected: id });
  render();
  changeProfile("set_input", { id, on });
}

function setCameraAudio(id, audio) {
  if (state.recording) return;
  const device = state.devices.find((d) => d.id === id);
  const existing = inputFor(device);
  if (existing) existing.audio = audio;
  // Saving re-applies the profile, which re-opens the camera with (or without) audio.
  changeProfile("set_camera_audio", { id, audio });
}

function onSourcesClick(event) {
  const target = event.target;
  const allow = target.closest("[data-allow]");
  if (allow) return allowAccess(allow.dataset.allow);
  const add = target.closest("[data-action=add]");
  if (add) {
    event.stopPropagation();
    if (add.dataset.kind === "screen") return openScreenSheet();
    if ($("add-menu").hidden) openAddMenu(add);
    else closeAddMenu();
    return;
  }
  const remove = target.closest("[data-remove]");
  if (remove) return removeInput(remove.dataset.kind, remove.dataset.remove);
  const rename = target.closest("[data-rename]");
  if (rename) {
    if (state.recording) return;
    state.editing = rename.dataset.rename;
    render();
    return;
  }
  const forget = target.closest("[data-forget]");
  if (forget) return removeInput(forget.dataset.kind, forget.dataset.forget);
}

function finishRename(editor, keep) {
  if (state.editing === null) return;
  const id = editor.dataset.nameFor;
  state.editing = null;
  const name = editor.value.trim();
  const device = state.devices.find((d) => d.id === id);
  if (keep && device && name !== nameOf(device)) {
    const existing = inputFor(device);
    if (existing) existing.name = name || null;
    render();
    changeProfile("set_input", { id, name });
  } else {
    render();
  }
}

function onSourcesKey(event) {
  const editor = event.target.closest(".name-edit");
  if (!editor) return;
  if (event.key === "Enter") finishRename(editor, true);
  if (event.key === "Escape") finishRename(editor, false);
}

async function togglePreviews() {
  state.previews = !state.previews;
  save("previews", state.previews);
  if (!state.previews) {
    state.previewUrl = {};
    state.previewSeq = {};
  }
  render();
  try {
    await invoke("set_previews", { on: state.previews });
  } catch (e) {
    showError(e);
  }
}

// ----------------------------------------------------------------- folder --

async function chooseFolder() {
  if (state.recording || !state.profile) return;
  try {
    const picked = await tauri.dialog.open({
      directory: true,
      multiple: false,
      defaultPath: state.profile.folder || undefined,
      title: `Save “${state.profile.name}” recordings in…`,
    });
    if (typeof picked === "string" && picked) await changeProfile("set_folder", { folder: picked });
  } catch (e) {
    showError(e);
  }
}

// -------------------------------------------------------------- recording --

function updateDock() {
  const n = selectedDevices().length;
  const missingOn = missingInputs().filter((i) => i.on).length;
  const record = $("record");
  document.body.classList.toggle("recording", state.recording);
  document.body.classList.toggle("busy", state.busy);
  record.disabled = state.busy || (!state.recording && n === 0);
  $("folder").disabled = state.recording;
  $("profile-button").disabled = state.recording || state.busy;

  // Busy means starting (not yet recording) or stopping (still recording).
  const starting = state.busy && !state.recording;
  const stopping = state.busy && state.recording;
  $("record-label").textContent = starting
    ? "Starting…"
    : stopping
      ? "Finishing…"
      : state.recording
        ? "Stop Recording"
        : "Record";

  if (starting) {
    $("dock-sub").textContent = "Opening devices";
  } else if (stopping) {
    $("dock-sub").textContent = "Finishing files…";
  } else if (state.recording) {
    $("dock-sub").textContent = `Saving ${plural(n, "source")}, each to its own file`;
  } else if (n === 0) {
    $("dock-sub").textContent = "Turn on an input to record";
  } else {
    $("dock-sub").textContent = missingOn
      ? `${plural(missingOn, "input")} not connected`
      : `${plural(n, "source")} → ${n === 1 ? "1 file" : n + " files"}`;
  }
}

async function toggleRecording() {
  if (state.busy) return;
  hideError();
  if (state.recording) return stop();
  return start();
}

async function start() {
  if (selectedDevices().length === 0) return;
  state.busy = true;
  $("saved").hidden = true;
  updateDock();
  try {
    await state.chain; // let earlier profile changes land first
    await invoke("start_recording");
    state.history = {}; // each take's sparklines start empty
    state.recording = true;
    startTimer();
    render(); // adds the sparklines
    ensurePolling();
  } catch (e) {
    showError(e);
  } finally {
    state.busy = false;
    updateDock();
  }
}

async function stop() {
  state.busy = true;
  updateDock();
  try {
    const report = await invoke("stop_recording");
    state.recording = false;
    state.recordingDir = null;
    stopTimer();
    showSaved(report);
  } catch (e) {
    state.recording = false;
    state.recordingDir = null;
    stopTimer();
    showError(e);
  } finally {
    state.busy = false;
    render(); // removes the sparklines
    resetMeters();
  }
}

// Poll while anything is switched on (health, meters, previews, timer).
function ensurePolling() {
  const wanted = state.recording || selectedDevices().length > 0;
  if (wanted && !state.poll) state.poll = setInterval(pollStatus, POLL_MS);
  if (!wanted && state.poll) {
    clearInterval(state.poll);
    state.poll = null;
  }
}

async function pollStatus() {
  if (state.polling) return; // previous request still running
  state.polling = true;
  try {
    const status = await invoke("status");
    if (status.busy) return; // devices are being opened; ask again shortly
    if (status.recording && state.recording) syncTimer(status.elapsed_ms);
    if (status.recording && state.recording && status.dir && status.dir !== state.recordingDir) {
      // Now the folder exists: show it in place of "…".
      state.recordingDir = status.dir;
      for (const el of document.querySelectorAll("[data-save-path]")) {
        const device = state.devices.find((d) => d.id === el.dataset.savePath);
        if (device) el.innerHTML = pathHtml(savePath(device));
      }
    }
    state.tracks = {};
    for (const track of status.tracks) state.tracks[track.id] = track;
    if (status.recording && state.recording) recordHistory(status.tracks);
    for (const device of selectedDevices()) updateRow(device, state.tracks[device.id]);
  } catch {
    /* a missed status update is harmless */
  } finally {
    state.polling = false;
    ensurePolling();
  }
}

function updateRow(device, track) {
  const health = document.querySelector(`[data-health="${CSS.escape(device.id)}"]`);
  if (health) {
    const level = healthLevel(track);
    health.querySelector(".dot").className = `dot ${level}`;
    health.querySelector(".health-text").textContent = describeHealth(device, track);
    health.title = track ? HEALTH_TITLES[level] : "";
  }
  drawSpark(device.id);
  const fill = document.querySelector(`[data-meter="${CSS.escape(device.id)}"]`);
  if (fill) {
    const level = track && track.meter != null ? track.meter : 0;
    fill.style.width = `${Math.round(level * 100)}%`;
    fill.classList.toggle("hot", level > 0.95);
  }
  if (track && track.preview_seq != null && state.previews &&
      track.preview_seq !== state.previewSeq[device.id]) {
    loadPreview(device.id, track.preview_seq);
  }
}

async function loadPreview(id, seq) {
  if (state.previewLoading.has(id)) return;
  state.previewLoading.add(id);
  try {
    const url = await invoke("preview", { id });
    const device = state.devices.find((d) => d.id === id);
    if (!url || !device || !isOn(device) || !state.previews) return;
    state.previewSeq[id] = seq;
    state.previewUrl[id] = url;
    const img = document.querySelector(`[data-preview="${CSS.escape(id)}"]`);
    if (img) {
      img.src = url;
      img.parentElement.classList.remove("waiting");
    }
  } catch {
    /* try again on the next poll */
  } finally {
    state.previewLoading.delete(id);
  }
}

function resetMeters() {
  document.querySelectorAll(".meter-fill").forEach((el) => {
    el.style.width = "0%";
    el.classList.remove("hot");
  });
}

function showSaved(report) {
  state.lastDir = report.dir;
  state.lastReport = report;
  const ok = report.tracks.filter((t) => !t.error).length;
  $("saved-title").textContent =
    `Saved ${plural(ok, "file")} · ${clock(report.duration_ms)}`;
  $("saved-files").innerHTML = report.tracks.map((t) => t.error
    ? `<li><span class="bad">✗</span>${escapeHtml(t.file)} <span class="why">${escapeHtml(t.error)}</span></li>`
    : t.dropouts
      ? `<li><span class="warn">⚠</span>${escapeHtml(t.file)} <span class="why">${plural(t.dropouts, "dropout")}, ${Math.round(t.lost_ms)} ms lost</span></li>`
      : `<li><span class="ok">✓</span>${escapeHtml(t.file)}</li>`
  ).join("");
  $("saved").hidden = false;
  if (report.problems.length) {
    showError(`Some tracks had problems: ${report.problems.join("; ")}`);
  }
}

// Bad takes happen: move the whole take (its folder) to the Trash, after asking.
async function deleteLast() {
  const report = state.lastReport;
  if (!report || state.recording || state.busy) return;
  const files = report.tracks.filter((t) => !t.error).length;
  const yes = await ask({
    title: "Delete this take?",
    text: `${plural(files, "file")} (${clock(report.duration_ms)}) will be moved to the Trash. ` +
      "You can still get them back from the Trash.",
    ok: "Move to Trash",
    danger: true,
    input: false,
  });
  if (!yes) return;
  try {
    await invoke("delete_take", { path: report.dir });
    state.lastDir = null;
    state.lastReport = null;
    $("saved").hidden = true;
    $("dock-sub").textContent = "Take moved to the Trash";
  } catch (e) {
    showError(e);
  }
}

async function revealLast() {
  if (!state.lastDir) return;
  try {
    await invoke("reveal", { path: state.lastDir });
  } catch (e) {
    showError(e);
  }
}

// ------------------------------------------------------------------ setup --

async function init() {
  applyTheme(load("theme", "auto"));
  const sources = $("sources");
  sources.addEventListener("change", onToggle);
  sources.addEventListener("click", onSourcesClick);
  sources.addEventListener("keydown", onSourcesKey);
  // Leaving the name field saves it.
  sources.addEventListener("focusout", (e) => {
    const editor = e.target.closest(".name-edit");
    if (editor) finishRename(editor, true);
  });
  $("record").addEventListener("click", toggleRecording);
  $("theme").addEventListener("click", toggleTheme);
  $("previews-toggle").addEventListener("click", togglePreviews);
  // Following the Mac: keep the switch in step when its setting changes.
  macDark.addEventListener("change", () => applyTheme(load("theme", "auto")));
  $("screen-sheet").addEventListener("click", onSheetClick);
  $("screen-sheet").addEventListener("change", onSheetChange);
  $("sheet-close").addEventListener("click", closeScreenSheet);
  $("sheet-cancel").addEventListener("click", closeScreenSheet);
  $("sheet-add").addEventListener("click", addPickedScreens);
  $("sheet-search").addEventListener("input", (e) => {
    sheet.query = e.target.value;
    renderSheet();
  });
  $("folder").addEventListener("click", chooseFolder);
  $("profile-button").addEventListener("click", (e) => {
    e.stopPropagation();
    if ($("profile-menu").hidden) openMenu();
    else closeMenu();
  });
  $("profile-menu").addEventListener("click", onMenu);
  $("add-menu").addEventListener("click", onAddMenu);
  document.addEventListener("click", (e) => {
    if (!$("profile-menu").hidden && !e.target.closest("#profile-menu")) closeMenu();
    if (!$("add-menu").hidden && !e.target.closest("#add-menu")) closeAddMenu();
  });
  $("banner-close").addEventListener("click", hideError);
  $("saved-close").addEventListener("click", () => { $("saved").hidden = true; });
  $("reveal").addEventListener("click", revealLast);
  $("delete-take").addEventListener("click", deleteLast);
  if (!/Mac/.test(navigator.platform)) $("reveal").textContent = "Show folder";

  // Space bar starts/stops recording (unless typing or a button has focus).
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      closeMenu();
      closeAddMenu();
      closeScreenSheet();
    }
    const typing = e.target instanceof HTMLButtonElement || e.target instanceof HTMLInputElement
      || e.target instanceof HTMLSelectElement;
    if (e.code === "Space" && !typing && $("dialog").hidden && $("screen-sheet").hidden) {
      e.preventDefault();
      toggleRecording();
    }
  });
  // Devices may have been plugged in while the window was in the background.
  window.addEventListener("focus", checkDevicesNow);
  setInterval(checkDevicesNow, DEVICE_CHECK_EVERY_MS);

  if (!state.previews) invoke("set_previews", { on: false }).catch(() => {});
  try {
    state.devices = await invoke("list_devices");
    state.permissions = await invoke("permissions");
    state.profile = await invoke("profiles_state");
    await migrateOldSettings();
    applyProfile(state.profile);
  } catch (e) {
    showError(e);
    render();
  }
}

init();
