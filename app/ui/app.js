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
//
// Track sheet. While recording, the list of inputs is replaced by a timeline
// with one track per file: snapshots of what each camera and screen has
// recorded, and the sound level of each microphone (see "track sheet").

"use strict";

const tauri = window.__TAURI__;
const invoke = tauri.core.invoke;

const KINDS = [
  { kind: "camera", title: "Cameras", add: "Add Camera", none: "No cameras added" },
  { kind: "microphone", title: "Microphones", add: "Add Microphone", none: "No microphones added" },
  { kind: "screen", title: "Screens", add: "Add Screen", none: "No screens added" },
];

const POLL_MS = 125;

const HEALTH_TITLES = {
  good: "Healthy: all data is arriving",
  struggling: "Struggling: data is arriving slowly or late",
  dropping: "Dropping: data was lost in the last few seconds",
  unknown: "Starting…",
};

// All data arrives, but the sound itself isn't right (`health.sound`).
const SOUND_TITLES = {
  no_sound: "No sound at all for 10 seconds. Is the microphone muted?",
  too_loud: "Too loud: the sound is distorted. Turn the microphone down or move it away.",
};

const state = {
  devices: [],
  profile: null, // { name, folder, inputs: [{kind, device_id, device_name, name, on, connected}], all }
  previews: load("previews", true),
  recording: false,
  busy: false,
  recordingDir: null, // the current take's folder, once it exists
  lastReport: null,
  poll: null,
  polling: false,
  // Profile changes run one at a time, in order.
  chain: Promise.resolve(),
  pending: 0,
  // Opening devices can take many seconds (a phone that doesn't answer), so
  // it runs beside the profile changes. See syncSelection().
  opening: null, // a promise while devices are being opened
  wanted: null, // the ids to switch on next, if that changed meanwhile
  setup: "[]", // what was last asked for
  // Which input's name or description is being typed (device id), if any.
  editing: null,
  // Latest per-device status and preview, so re-rendering doesn't flicker.
  tracks: {},
  previewSeq: {},
  previewUrl: {},
  previewLoading: new Set(),
  // While recording: what each track has recorded so far, per device id.
  takes: {},
  // macOS permission per kind: "granted", "denied", "not_determined", "restricted".
  permissions: {},
  // The same per application with a chosen size, for resizing its windows, and
  // those macOS is asking about right now.
  resize: {},
  asking: new Set(),
};

const $ = (id) => document.getElementById(id);

// Small line icons for the section headings.
const KIND_ICONS = {
  camera: `<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.5" y="4" width="9" height="8" rx="1.5"/><path d="M10.5 7l4-2v6l-4-2"/></svg>`,
  microphone: `<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="5.5" y="1.5" width="5" height="8.5" rx="2.5"/><path d="M3 8a5 5 0 0 0 10 0M8 13v1.5"/></svg>`,
  screen: `<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.5" y="2.5" width="13" height="9" rx="1.5"/><path d="M5.5 14.5h5M8 11.5v3"/></svg>`,
};

// A phone settles onto a cable, and its screen shows up on the Mac. Moves in
// style.css (".plug-in"); standing still, it shows the phone plugged in.
const PLUG_IN_ART = `<svg viewBox="0 0 200 92" aria-hidden="true">
  <rect class="body" x="17" y="17" width="72" height="51" rx="5"/>
  <rect class="body" x="6" y="70" width="94" height="7" rx="3.5"/>
  <g class="mirror"><rect x="44" y="25" width="18" height="35" rx="4"/><path d="M50.5 29h5"/></g>
  <path class="cable" d="M162 78v1q0 9-9 9h-24c-16 0-13-14.5-29-14.5"/>
  <path class="light" pathLength="100" d="M162 78v1q0 9-9 9h-24c-16 0-13-14.5-29-14.5"/>
  <rect class="plug" x="158" y="61" width="8" height="8" rx="1.5"/>
  <rect class="plug" x="156" y="68" width="12" height="11" rx="3"/>
  <g class="phone"><rect class="body" x="146" y="10" width="32" height="57" rx="7"/>
    <rect class="lit" x="149" y="13" width="26" height="51" rx="4.5"/><path d="M158.5 17.5h7"/></g>
</svg>`;
const PHONE_ICON = `<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="4" y="1.5" width="8" height="13" rx="2"/><path d="M7 12.5h2"/></svg>`;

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

function deviceById(id) {
  return state.devices.find((d) => d.id === id);
}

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

/** What the user says a device shows or hears, or "". */
function descriptionOf(device) {
  return inputFor(device)?.description || "";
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

/**
 * Get the profile from Rust in turn, and apply it. With more changes waiting,
 * only the last answer is applied: an earlier one would briefly undo what the
 * window already shows (say, bring back a row that was just removed).
 */
function fetchProfile(command, args) {
  return queue(async () => {
    let view;
    try {
      view = await invoke(command, args);
    } catch (e) {
      showError(e);
      view = await invoke("profiles_state"); // show what is really saved
    }
    if (state.pending === 1) applyProfile(view);
  });
}

/** Ask Rust to change the profile with `command`, then apply the result. */
function changeProfile(command, args) {
  return fetchProfile(command, args);
}

function renderProfile() {
  if (!state.profile) return;
  $("profile-name").textContent = state.profile.name;
  $("folder-path").textContent = tildePath(state.profile.folder);
  $("folder").title = state.profile.folder;
}

// Open the switched-on devices (for preview + health) and close the others.
// Does nothing if the same devices were already asked for, set up the same
// way, so a device that won't open isn't tried again on every redraw.
function syncSelection({ retry = false } = {}) {
  ensurePolling();
  const devices = selectedDevices();
  const setup = JSON.stringify(devices.map((d) => {
    const input = inputFor(d);
    return [d.id, !!input.audio, input.mode || null, chosenSize(d)];
  }));
  if (setup === state.setup && !retry) return;
  state.setup = setup;
  state.wanted = devices.map((d) => d.id);
  if (!state.opening) state.opening = openWanted();
}

/** Open what's wanted; if that changes meanwhile, go again with the newest. */
async function openWanted() {
  while (state.wanted) {
    const ids = state.wanted;
    state.wanted = null;
    try {
      const problems = await invoke("select_devices", { ids });
      // Not worth telling if the user has already changed something.
      if (problems.length && !state.wanted) showError(problems.join("\n"));
    } catch (e) {
      if (!state.wanted) state.setup = null; // try again next time
      showError(e);
    }
  }
  state.opening = null;
}

function forgetLive(id) {
  delete state.tracks[id];
  delete state.previewUrl[id];
  delete state.previewSeq[id];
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

let cancelAsk = null; // closes the dialog, if it's open

/**
 * Show the small dialog. Resolves to the typed text (trimmed), `true` for a
 * confirmation without a text field, or `null` if cancelled.
 */
function ask({ title, text = "", value = "", placeholder = "", ok = "OK", cancel = "Cancel", danger = false, input = true }) {
  cancelAsk?.(); // there's only one dialog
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
    $("dialog-cancel").textContent = cancel;
    dialog.hidden = false;
    // For destructive questions, start on Cancel so Enter can't destroy anything by accident.
    (input ? field : danger ? $("dialog-cancel") : $("dialog-ok")).focus();
    if (input) field.select();

    const finish = (result) => {
      dialog.hidden = true;
      cancelAsk = null;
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
    cancelAsk = onCancel;
    const onKey = (e) => {
      if (e.key !== "Escape") return;
      e.stopPropagation(); // only this dialog, not a window under it
      finish(null);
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

/// The devices that matter to the list: all but the applications and windows
/// that aren't in the profile. Those come, go and change title all the time.
function shownDevices(devices) {
  const inputs = state.profile?.inputs || [];
  return devices.filter((d) => !d.app || inputs.some((i) => i.kind === d.kind
    && (i.device_id === d.id || i.connected === d.id || i.device_name === d.name)));
}

async function refreshDevices() {
  if (state.recording || state.busy || checkingDevices) return;
  checkingDevices = true;
  try {
    const devices = await invoke("list_devices");
    // Coming back from System Settings: the permissions may have changed too.
    const permissions = await invoke("permissions");
    await refreshResize();
    if (state.recording) return;
    const allowed = JSON.stringify(permissions) !== JSON.stringify(state.permissions);
    const changed = JSON.stringify(shownDevices(devices)) !== JSON.stringify(shownDevices(state.devices));
    state.devices = devices;
    state.permissions = permissions;
    if (!changed && !allowed) return;
    // Which inputs are connected may have changed: ask for the profile again.
    if (allowed) state.setup = null; // what couldn't be opened may work now
    await fetchProfile("profiles_state");
  } catch {
    /* tried again shortly */
  } finally {
    checkingDevices = false;
  }
}

/// "Add screen capture" is open: a phone plugged in now shows up in it.
async function refreshSheetPhones() {
  const phones = (devices) => devices.filter((d) => d.phone).map((d) => d.id).join();
  const devices = await invoke("list_devices").catch(() => null);
  if (!devices || $("screen-sheet").hidden || phones(devices) === phones(state.devices)) return;
  state.devices = devices;
  sheet.picked = sheet.picked.filter((id) => deviceById(id));
  renderSheet();
}

/// The periodic check, skipped while it would get in the way: recording,
/// typing a name, or a menu or dialog open (redrawing would close them).
function checkDevicesNow() {
  const inTheWay = document.hidden
    || document.querySelector(".name-edit")
    || !$("add-menu").hidden || !$("profile-menu").hidden
    || !$("dialog").hidden || !$("screen-sheet").hidden || !$("result").hidden;
  if (!inTheWay) refreshDevices();
  else if (!document.hidden && !$("screen-sheet").hidden) refreshSheetPhones();
}

// "30 fps · 8.1 Mb/s · 2 drops" — what a switched-on device is doing.
function describeHealth(device, track) {
  if (!track) return state.pending || state.opening ? "Opening…" : "Couldn't open";
  const h = track.health;
  const parts = [];
  if (h.reason) parts.push(capitalize(h.reason));
  else if (h.rate != null && device.kind === "camera") parts.push(`${Math.round(h.rate)} fps`);
  else if (h.rate != null && device.kind === "microphone") parts.push(`${(h.rate / 1000).toFixed(1)} kHz`);
  else if (h.max_rate != null && h.level !== "unknown") {
    // Screens have no steady rate: a new frame only comes when something changes.
    const size = chosenSize(device);
    const detail = size ? `${size.width}×${size.height}` : device.detail;
    if (!h.bits_per_second && detail) parts.push(detail);
    parts.push(`up to ${Math.round(h.max_rate)} fps`);
  }
  if (h.bits_per_second) parts.push(formatBits(h.bits_per_second).replace(" ", "\u00a0")); // kept on one line
  if (h.dropouts) parts.push(plural(h.dropouts, "drop"));
  if (parts.length === 0) parts.push(h.level === "unknown" ? "Starting…" : (device.detail || "Ready"));
  return parts.join(" · ");
}

function healthLevel(track) {
  if (!track) return state.pending || state.opening ? "unknown" : "dropping";
  return track.health.level;
}

const PENCIL = `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M10.5 3.5l2 2M3 13l1-3.5 7-7 2 2-7 7z" /></svg>`;

function nameHtml(device) {
  const name = nameOf(device);
  if (state.editing === device.id && state.editingField === "name") {
    return `<input class="name-edit" data-name-for="${escapeHtml(device.id)}" value="${escapeHtml(name)}"
              placeholder="${escapeHtml(device.name)}" maxlength="60" spellcheck="false" aria-label="Name for ${escapeHtml(device.name)}">`;
  }
  const main = name
    ? `<span class="input-name">${escapeHtml(name)}</span><span class="device-name">${escapeHtml(device.name)}</span>`
    : `<span class="input-name">${escapeHtml(device.name)}</span>`;
  return `${main}<button class="rename" data-rename="${escapeHtml(device.id)}" title="Name this input (used in file names)"
            aria-label="Rename ${escapeHtml(device.name)}">${PENCIL}</button>`;
}

/// The line under the name that says what the input shows or hears, for
/// whoever (or whatever) edits the recording. Click it to change it.
function descriptionHtml(device) {
  const text = descriptionOf(device);
  const id = escapeHtml(device.id);
  if (state.editing === device.id && state.editingField === "description") {
    const example = device.kind === "microphone" ? "e.g. the guest's own microphone"
      : device.kind === "camera" ? "e.g. Wide shot of the host and guest" : "e.g. Slides for the demo";
    return `<input class="name-edit description-edit" data-name-for="${id}" value="${escapeHtml(text)}"
              placeholder="${example}" maxlength="300" aria-label="Description of ${escapeHtml(nameOf(device) || device.name)}">`;
  }
  if (!text && !isOn(device)) return "";
  return `<button class="description ${text ? "" : "empty"}" data-describe="${id}"
            title="What this input shows or hears. Saved in session.json with each recording.">${
              text ? escapeHtml(text) : "Add a description…"}</button>`;
}

/// The × that takes an input out of the profile, connected or not.
function removeButton(kind, id, name) {
  return `<button class="remove" data-remove="${escapeHtml(id)}" data-kind="${kind}"
              title="Remove from this profile" aria-label="Remove ${escapeHtml(name)}">
        <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3 3l6 6M9 3l-6 6" /></svg>
      </button>`;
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
      <span class="row-text">
        <div class="row-name">${nameHtml(d)}</div>
        ${descriptionHtml(d)}
        <div class="row-detail">${detail}</div>
        ${on ? savePathHtml(d) : ""}
        ${permissionLine(d)}
        ${on ? modePicker(d) : ""}
        ${on ? sizePicker(d) : ""}
        ${on ? audioCheck(d) : ""}
      </span>
      ${preview}
      ${meter}
      ${removeButton(d.kind, d.id, nameOf(d) || d.name)}
      <span class="tag">${escapeHtml(d.label)}</span>
    </div>`;
}

// Where a switched-on input's file goes. Each recording gets a new folder
// (recording_1, recording_2, …), shown as "…" here.
function savePath(d) {
  const file = inputFor(d)?.file;
  if (!file || !state.profile) return "";
  return `${tildePath(state.profile.folder)}/…/${file}`;
}

/// A path that only wraps between folders, never inside a name.
function pathHtml(path) {
  return path.split("/").map((part, i, all) => `<span>${escapeHtml(part)}${i < all.length - 1 ? "/" : ""}</span>`).join("<wbr>");
}

function savePathHtml(d) {
  const path = savePath(d);
  if (!path) return "";
  return `<div class="save-path"
       title="Each recording gets its own folder: recording_1, recording_2, …">${pathHtml(path)}</div>`;
}

// Inputs macOS hasn't given access to yet: a button to ask (or to open the
// right page of System Settings if the answer was no).
function permissionLine(device) {
  const kind = device.phone ? "camera" : device.kind; // macOS treats phones as cameras
  const perm = state.permissions[kind];
  if (!perm || perm === "granted" || state.recording) return "";
  const what = { camera: "cameras", microphone: "microphones", screen: "the screen" }[kind];
  const note = kind === "screen" ? " Restart Tinybooth after allowing it." : "";
  return `
    <div class="permission" title="macOS hasn't allowed Tinybooth to use ${what}.${note}">
      <span>No permission</span>
      <button class="allow" data-allow="${kind}">Allow access…</button>
    </div>`;
}

async function allowAccess(kind) {
  try {
    state.permissions[kind] = await invoke("allow_access", { kind });
    if (state.permissions[kind] === "granted") {
      render();
      syncSelection({ retry: true });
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
  const device = deviceById(id);
  const existing = device && inputFor(device);
  if (existing) existing.mode = mode;
  forgetLive(id); // the camera re-opens in the new mode
  render();
  changeProfile("set_camera_mode", { id, mode });
}

function onModeChange(select) {
  const id = select.dataset.res || select.dataset.fps;
  const device = deviceById(id);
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

// Applications and windows: the size to record at. Tinybooth resizes the
// window to that shape, which macOS allows per application; without that, or
// if the window can't, the video has bars around it.
function sizePicker(device) {
  if (!device.app) return "";
  const id = escapeHtml(device.id);
  const name = escapeHtml(device.app);
  if (!device.sizes.length) {
    return `
      <div class="mode-picker">
        <select class="mode-select fixed" disabled aria-label="Video size">
          <option data-window-size="${id}">${windowSize(device)}</option>
        </select>
      </div>
      <div class="size-note"><strong>${name} can't be resized automatically.</strong>
        To change the video's size, resize its window yourself before you record.</div>`;
  }
  const size = chosenSize(device);
  const options = device.sizes.map(({ width, height }) => {
    const selected = size && size.width === width && size.height === height ? "selected" : "";
    return `<option value="${width}x${height}" ${selected}>${width}×${height} · ${aspectName(width, height)}</option>`;
  }).join("");
  return `
    <div class="mode-picker">
      <select class="mode-select" data-size="${id}" aria-label="Video size" ${state.recording ? "disabled" : ""}
              title="Resizes the window to this shape and records at this size">
        <option value="" ${size ? "" : "selected"}>Window's own size</option>
        ${options}
      </select>
    </div>
    ${size ? `<div data-size-note="${id}">${sizeNote(device)}</div>` : ""}`;
}

/** The size chosen for an application's video; null = the window's own. */
function chosenSize(device) {
  return (device.sizes?.length && inputFor(device)?.size) || null;
}

/** What the video measures at the window's own size, in pixels. */
function windowSize(device) {
  const window = state.tracks[device.id]?.window;
  return window ? `${window.width}×${window.height} px` : "Window's own size";
}

/** Why a video of a chosen size will have bars, and what to do about it. */
function sizeNote(device) {
  const size = chosenSize(device);
  const window = state.tracks[device.id]?.window;
  if (!size || window?.fills) return "";
  const name = escapeHtml(device.app);
  const permission = state.resize[device.id];
  if (state.asking.has(device.id)) {
    return `<div class="size-note">macOS is asking: click Allow and Tinybooth resizes ${name} for you.</div>`;
  }
  if (permission === "denied" || permission === "not_determined") {
    return `
      <div class="permission" title="Tinybooth only uses this to resize the window you record.">
        <span>Tinybooth isn't allowed to resize ${name}, so the video gets bars</span>
        <button class="allow" data-allow-resize="${escapeHtml(device.id)}">Allow access…</button>
      </div>`;
  }
  if (window?.refused) {
    return `<div class="size-note">${name} didn't take this shape, so the video gets bars.
      If it's in full screen, leave that and pick the size again.</div>`;
  }
  return "";
}

function updateSizeNote(device) {
  const element = document.querySelector(`[data-size-note="${CSS.escape(device.id)}"]`);
  if (!element) return;
  const html = sizeNote(device);
  // Only when it says something else: a button being clicked must stay.
  if (element.dataset.html === html) return;
  element.dataset.html = html;
  element.innerHTML = html;
}

async function setFrameSize(select) {
  if (state.recording) return;
  const id = select.dataset.size;
  const [width, height] = select.value.split("x").map(Number);
  const size = select.value ? { width, height } : null;
  const existing = inputFor(deviceById(id));
  if (existing) existing.size = size;
  forgetLive(id); // it opens again, at the new size
  render();
  changeProfile("set_frame_size", { id, size });
  if (size) allowResize(id, { settings: false }); // macOS asks the first time
}

/**
 * Let macOS ask to resize an application, and wait for the answer.
 * `settings`: if it's no, open the page of System Settings to change it.
 */
async function allowResize(id, { settings }) {
  if (state.asking.has(id)) return;
  state.asking.add(id);
  // Usually it's allowed already and answers at once: don't flash a note.
  const note = setTimeout(() => updateSizeNote(deviceById(id)), 400);
  try {
    state.resize[id] = await invoke("allow_resize", { id, settings });
  } catch (e) {
    showError(e);
  } finally {
    clearTimeout(note);
    state.asking.delete(id);
    const device = deviceById(id);
    if (device) updateSizeNote(device);
  }
}

/** Look again whether the applications with a chosen size may be resized. */
async function refreshResize() {
  const devices = selectedDevices().filter(chosenSize);
  if (!devices.length) return;
  const answers = await invoke("resize_permissions", { ids: devices.map((d) => d.id) });
  Object.assign(state.resize, answers);
  for (const device of devices) updateSizeNote(device);
}

// Record sound into the video file: a camera's own microphone, or what a
// screen or application plays.
function audioCheck(device) {
  if (!device.has_audio) return "";
  const label = device.kind === "camera" ? "Record audio from this camera"
    : device.phone ? `Record audio from ${escapeHtml(device.name)}`
    : device.app ? `Record audio from ${escapeHtml(device.app)}` : "Record this Mac's audio";
  const audio = Boolean(inputFor(device)?.audio);
  return `
    <label class="audio-check">
      <input type="checkbox" data-audio="${escapeHtml(device.id)}" ${audio ? "checked" : ""}
             ${state.recording ? "disabled" : ""}>
      ${label}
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
        ${input.description ? `<div class="description">${escapeHtml(input.description)}</div>` : ""}
        <div class="row-detail">Not connected${input.on ? " · plug it in to record it" : ""}</div>
      </span>
      ${removeButton(input.kind, input.device_id, input.name || input.device_name)}
      <span class="tag"></span>
    </div>`;
}

/// Set while the list is being replaced. A browser may say a field that's
/// removed with it was "left", which isn't the user finishing it.
let redrawing = false;

function replaceSources(html) {
  redrawing = true;
  $("sources").innerHTML = html;
  redrawing = false;
}

function render() {
  const main = $("sources");
  // Keep what's being typed into a name field across a redraw.
  const typing = main.querySelector(".name-edit");
  const typed = typing ? { id: typing.dataset.nameFor, field: fieldOf(typing), value: typing.value } : null;
  // Only the inputs added to this profile are listed; each section's "Add …"
  // button adds more. Empty sections say so.
  const added = state.devices.filter((d) => inputFor(d));
  // One "Hide previews" for all of them, in the header, while any camera or
  // screen is on.
  const previewsButton = $("previews-toggle");
  previewsButton.hidden = !added.some((d) => d.kind !== "microphone" && isOn(d));
  previewsButton.textContent = state.previews ? "Hide previews" : "Show previews";
  if (state.recording) {
    replaceSources(trackSheetHtml());
    updateDock();
    drawTracks();
    return;
  }
  replaceSources(KINDS.map(({ kind, title, add, none }) => {
    const devices = added.filter((d) => d.kind === kind);
    const missing = missingInputs(kind);
    const rows = devices.map(deviceRow).join("") + missing.map(missingRow).join("");
    return `
      <section class="group">
        <h2>
          <span class="group-title">${KIND_ICONS[kind]}<span>${title}</span></span>
          <span class="group-actions">${addButton(kind, add)}</span>
        </h2>
        ${rows ? `<div class="card">${rows}</div>` : `<div class="group-empty">${none}</div>`}
      </section>`;
  }).join(""));
  const editor = main.querySelector(".name-edit");
  if (editor) {
    if (typed && typed.id === editor.dataset.nameFor && typed.field === fieldOf(editor)) {
      editor.value = typed.value;
      editor.focus();
    } else {
      editor.focus();
      editor.select();
    }
  }
  updateDock();
}

function addButton(kind, label) {
  return `<button class="add-input" data-action="add" data-kind="${kind}" aria-haspopup="${kind === "screen" ? "dialog" : "menu"}">
      <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M6 2v8M2 6h8" /></svg>${label}</button>`;
}

/// What a switched-off row says under its name.
function offDetail(d) {
  if (d.window) return "Application window";
  if (d.app) return "Application, front window";
  return d.detail || "";
}

// ------------------------------------------------------------ track sheet --
// The window while recording: a time ruler and one track per file, growing
// to the right as it records. Cameras and screens show snapshots of what was
// recorded, microphones their level, and a yellow mark shows where data was
// lost or the device struggled.
//
// All of it comes from the previews and levels the window already gets; the
// files being written are never touched. What's kept per track stays small
// however long the take: when a list is full, every other entry goes and new
// ones are added half as often.

const RULER_STEPS_S = [10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];
const RULER_LABEL_PX = 194; // roughly how far apart the ruler's times are
const SNAPSHOT_EVERY_MS = 2000;
const SNAPSHOTS_MAX = 120;
const LEVEL_EVERY_MS = 250;
const LEVELS_MAX = 600;
const LANE_PX = 46;

/// What has been recorded from one device in this take.
function takeOf(id) {
  return (state.takes[id] ||= {
    snapshots: [], // { at, image }, oldest first
    every: SNAPSHOT_EVERY_MS,
    live: null, // the newest picture, shown at the recording end
    levels: [], // loudest level (0 to 1) in each `levelEvery` ms
    levelEvery: LEVEL_EVERY_MS,
    marks: [], // times (ms) of dropouts and struggles
    drops: null, // dropouts so far; null until the first status
    dropsBefore: 0, // dropouts from before this take
    health: "good",
  });
}

/// A track's status counting only the dropouts of this take.
function sinceStart(id, track) {
  const before = state.recording ? state.takes[id]?.dropsBefore : 0;
  if (!track || !before) return track;
  return { ...track, health: { ...track.health, dropouts: Math.max(0, track.health.dropouts - before) } };
}

/// Note levels and trouble from a status update.
function recordTracks(tracks, elapsed) {
  for (const track of tracks) {
    const take = takeOf(track.id);
    const { dropouts, sound } = track.health;
    // A silent or too loud microphone lost nothing, so it gets no mark.
    const level = sound ? "good" : track.health.level;
    if (take.drops === null) take.drops = take.dropsBefore = dropouts;
    const trouble = (l) => l === "struggling" || l === "dropping";
    const worse = trouble(level) && !trouble(take.health);
    const last = take.marks[take.marks.length - 1] ?? -Infinity;
    if ((dropouts > take.drops || worse) && elapsed - last >= 1000) take.marks.push(elapsed);
    take.drops = dropouts;
    take.health = level;

    if (track.meter == null) continue;
    let slot = Math.floor(elapsed / take.levelEvery);
    while (slot >= LEVELS_MAX) {
      const pairs = [];
      for (let i = 0; i < take.levels.length; i += 2) {
        pairs.push(Math.max(take.levels[i] || 0, take.levels[i + 1] || 0));
      }
      take.levels = pairs;
      take.levelEvery *= 2;
      slot = Math.floor(elapsed / take.levelEvery);
    }
    take.levels[slot] = Math.max(take.levels[slot] || 0, track.meter);
  }
}

/// A new preview arrived: it becomes the live picture, and every so often
/// also a snapshot that stays on the track.
function addSnapshot(id, url) {
  const take = takeOf(id);
  const at = timer.shown;
  const picture = new Image();
  picture.onload = () => {
    if (!picture.naturalWidth || state.takes[id] !== take) return;
    // Kept at the size it is drawn (for sharp displays), not full size.
    const image = document.createElement("canvas");
    image.height = LANE_PX * 2;
    image.width = Math.max(1, Math.round(image.height * picture.naturalWidth / picture.naturalHeight));
    image.getContext("2d").drawImage(picture, 0, 0, image.width, image.height);
    take.live = image;
    const last = take.snapshots[take.snapshots.length - 1];
    if (last && at - last.at < take.every) return;
    take.snapshots.push({ at, image });
    if (take.snapshots.length > SNAPSHOTS_MAX) {
      take.snapshots = take.snapshots.filter((_, i) => i % 2 === 0);
      take.every *= 2;
    }
  };
  picture.src = url;
}

/// "1920×1080", "48 kHz · 1 ch"
function trackDetail(d) {
  const input = inputFor(d);
  const mode = input?.mode || chosenSize(d);
  const detail = mode ? `${mode.width}×${mode.height}` : (d.detail || "").replace(/(\d)x(\d)/g, "$1×$2");
  return d.has_audio && input?.audio ? `${detail} · with audio` : detail;
}

function trackHtml(d) {
  const id = escapeHtml(d.id);
  const name = nameOf(d) || d.name;
  const track = sinceStart(d.id, state.tracks[d.id]);
  const health = `<span class="health" data-health="${id}">
      <span class="dot ${healthLevel(track)}"></span>
      <span class="health-text">${escapeHtml(describeHealth(d, track))}</span>
    </span>`;
  // A microphone's status sits under its name, leaving its waveform clear.
  const mic = d.kind === "microphone";
  const shows = mic ? "Sound level" : "Snapshots";
  return `
    <div class="track">
      <div class="track-label" title="${escapeHtml([descriptionOf(d), inputFor(d)?.file].filter(Boolean).join("\n"))}">
        <div class="row-name"><span class="input-name">${escapeHtml(name)}</span>${
          name === d.name ? "" : `<span class="device-name">${escapeHtml(d.name)}</span>`}</div>
        <div class="track-detail">${mic ? health : escapeHtml(trackDetail(d))}</div>
      </div>
      <div class="lane">
        <canvas data-lane="${id}" role="img" aria-label="${shows} recorded from ${escapeHtml(name)}"></canvas>
        ${mic ? "" : health}
      </div>
    </div>`;
}

function trackSheetHtml() {
  const groups = KINDS.map(({ kind, title }) => {
    const devices = selectedDevices().filter((d) => d.kind === kind);
    if (!devices.length) return "";
    return `
      <section class="track-group">
        <h2>${KIND_ICONS[kind]}<span>${title}</span><span class="track-count">${devices.length} recording</span></h2>
        <div class="card">${devices.map(trackHtml).join("")}</div>
      </section>`;
  }).join("");
  return `
    <div class="tracks" id="tracks">
      <div class="ruler" aria-hidden="true"><div class="ruler-times" id="ruler"></div></div>
      ${groups}
      <div class="playhead" aria-hidden="true"></div>
    </div>`;
}

/// The ruler's times: "05:00", from an hour on "1:05:00".
function rulerTime(s) {
  return clock(s * 1000).replace(/^00:/, "").replace(/^0(\d:\d\d:)/, "$1");
}

/// How much time fits across the tracks: it zooms out in steps, so the
/// recording end never reaches the right edge.
function timeScale(width, ms) {
  const labels = Math.max(2, Math.round(width / RULER_LABEL_PX));
  const fits = (s) => ms <= s * labels * 1000 * 0.85;
  let step = RULER_STEPS_S.find(fits);
  if (!step) for (step = 7200; !fits(step);) step *= 2;
  return { step, labels, pxPerMs: width / (step * labels * 1000) };
}

function drawTracks() {
  const sheetEl = $("tracks");
  const ruler = $("ruler");
  if (!sheetEl || !ruler.clientWidth) return;
  const width = ruler.clientWidth;
  const elapsed = timer.shown;
  const { step, labels, pxPerMs } = timeScale(width, elapsed);
  const key = `${step}/${labels}`;
  if (ruler.dataset.key !== key) {
    ruler.dataset.key = key;
    ruler.innerHTML = Array.from({ length: labels }, (_, i) => `<span>${rulerTime(i * step)}</span>`).join("");
  }
  const end = elapsed * pxPerMs;
  sheetEl.style.setProperty("--end", `${end}px`);

  const style = getComputedStyle(document.documentElement);
  const color = (name) => style.getPropertyValue(name).trim();
  const colors = { clip: color("--clip"), audio: color("--audio"), bar: color("--bar"), mark: color("--mark") };
  for (const canvas of sheetEl.querySelectorAll("[data-lane]")) {
    drawLane(canvas, deviceById(canvas.dataset.lane), { width, end, pxPerMs, colors });
  }
}

function drawLane(canvas, device, { width, end, pxPerMs, colors }) {
  if (!device) return;
  const ratio = window.devicePixelRatio || 1;
  if (canvas.width !== Math.round(width * ratio)) {
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(LANE_PX * ratio);
  }
  const ctx = canvas.getContext("2d");
  ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
  ctx.clearRect(0, 0, width, LANE_PX);
  if (end < 0.5) return;
  const take = takeOf(device.id);
  const mic = device.kind === "microphone";
  ctx.save();
  // Everything stays inside the recorded part: rounded on the left, open on
  // the right where it's still growing.
  ctx.beginPath();
  ctx.roundRect(0, 0, end, LANE_PX, [4, 0, 0, 4]);
  ctx.clip();
  ctx.fillStyle = mic ? colors.audio : colors.clip;
  ctx.fillRect(0, 0, end, LANE_PX);
  if (mic) drawLevels(ctx, take, end, pxPerMs, colors.bar);
  else if (state.previews) drawSnapshots(ctx, take, end, pxPerMs);
  ctx.fillStyle = colors.mark;
  for (const at of take.marks) ctx.fillRect(Math.min(at * pxPerMs, end - 3), 0, 3, LANE_PX);
  ctx.restore();
}

/// Bars 3px wide, 2px apart; each as tall as the loudest moment it covers.
function drawLevels(ctx, take, end, pxPerMs, color) {
  ctx.fillStyle = color;
  for (let x = 4; x + 3 <= end; x += 5) {
    const from = Math.floor(x / pxPerMs / take.levelEvery);
    const to = Math.max(from + 1, Math.floor((x + 5) / pxPerMs / take.levelEvery));
    let level = 0;
    for (let i = from; i < to; i++) level = Math.max(level, take.levels[i] || 0);
    const height = 8 + 30 * Math.min(1, level);
    ctx.beginPath();
    ctx.roundRect(x, (LANE_PX - height) / 2, 3, height, 1);
    ctx.fill();
  }
}

/// A filmstrip: each frame is the snapshot taken nearest that time, and the
/// one at the recording end is live.
function drawSnapshots(ctx, take, end, pxPerMs) {
  if (!take.live) return;
  const frame = LANE_PX * take.live.width / take.live.height;
  const gap = 1;
  // A frame stays empty if nothing was seen around then (previews hidden).
  const reach = Math.max((frame + gap) / pxPerMs, take.every * 1.5);
  let i = 0;
  for (let x = 0; x < end; x += frame + gap) {
    const at = x / pxPerMs;
    const list = take.snapshots;
    while (i + 1 < list.length && Math.abs(list[i + 1].at - at) <= Math.abs(list[i].at - at)) i++;
    if (list[i] && Math.abs(list[i].at - at) <= reach) ctx.drawImage(list[i].image, x, 0, frame, LANE_PX);
  }
  ctx.fillRect(end - frame - 2 * gap, 0, frame + 2 * gap, LANE_PX); // the clip's color, as an edge
  ctx.drawImage(take.live, end - frame, 0, frame, LANE_PX);
}

// ------------------------------------------------- "Add screen capture" --

const sheet = {
  query: "",
  // Picked card ids (displays and apps), in the order picked.
  picked: [],
  // app card id -> the input to add: the app's (its front window) or one window's.
  windowOf: {},
  // id -> data URL of a still picture (null: none could be made).
  thumbs: {},
  // app id -> data URL of its icon (null: none). Kept between openings.
  icons: {},
  openedAt: 0,
  lastFocus: null,
};

function openScreenSheet() {
  if (state.recording || state.busy) return;
  closeAddMenu();
  Object.assign(sheet, { query: "", picked: [], windowOf: {}, thumbs: {}, openedAt: performance.now(), lastFocus: document.activeElement });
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

/// The cards: displays, phones, and applications (each once; windows are in
/// its menu).
function sheetCards() {
  const screens = state.devices.filter((d) => d.kind === "screen");
  const q = sheet.query.trim().toLowerCase();
  const matches = (d) => !q || [d.name, d.detail, ...windowsOf(d).map((w) => w.window)]
    .some((t) => (t || "").toLowerCase().includes(q));
  return [
    screens.filter((d) => !d.app && !d.phone && matches(d)),
    screens.filter((d) => d.phone && matches(d)),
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
  const thumb = d.phone ? null : sheet.thumbs[d.id];
  const detail = (d.detail || "") + (added ? ", added" : "");
  // The app's own icon; its first letter until (or unless) that loads.
  const icon = sheet.icons[d.id];
  // Displays: a monitor. Phones: a phone, also in place of a picture (one
  // would take seconds to get).
  const letter = !d.app ? `<span class="sheet-letter sheet-display" aria-hidden="true">${d.phone ? PHONE_ICON : KIND_ICONS.screen}</span>` : icon
    ? `<img class="sheet-icon" src="${icon}" alt="">`
    : `<span class="sheet-letter" data-icon-of="${escapeHtml(d.id)}" aria-hidden="true">${escapeHtml(d.name.trim()[0]?.toUpperCase() || "?")}</span>`;
  // A picked app with several windows: all of them, or just one?
  const windows = windowsOf(d);
  const choose = checked && windows.length > 1
    ? `<select class="sheet-window" data-window-of="${escapeHtml(d.id)}" aria-label="Which ${escapeHtml(d.name)} window to record">
         <option value="${escapeHtml(d.id)}">Whichever is in front</option>
         ${windows.map((w) => `<option value="${escapeHtml(w.id)}" ${sheet.windowOf[d.id] === w.id ? "selected" : ""} ${isAdded(w.id) ? "disabled" : ""}>${escapeHtml(w.window)}</option>`).join("")}
       </select>`
    : "";
  return `<div class="sheet-card-wrap">
      <button class="sheet-card" role="checkbox" aria-checked="${checked}" data-pick="${escapeHtml(d.id)}" ${added ? "disabled" : ""}>
        <span class="sheet-thumb ${thumb === undefined ? "waiting" : ""}">${thumb ? `<img src="${thumb}" alt="">` : d.phone ? PHONE_ICON : ""}</span>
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

/// How to get a phone in the list. It shows up by itself once plugged in (see
/// refreshSheetPhones). The list is drawn anew with every click, so the
/// drawing is told how far along it was.
function plugInCard() {
  const since = Math.round(performance.now() - sheet.openedAt);
  return `<div class="plug-in" style="--since: -${since}ms">
      ${PLUG_IN_ART}
      <div>
        <strong>Plug in your iPhone or iPad</strong>
        <p>Connect it to this Mac with a USB-C or Lightning cable, unlock it and tap <b>Trust</b>. It shows up here by itself.</p>
      </div>
    </div>`;
}

function renderSheet() {
  const [displays, phones, apps] = sheetCards();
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
  if (searching && !displays.length && !phones.length && !apps.length) {
    body.innerHTML = `<div class="sheet-note"><strong>No matches</strong><span>An app has to be open to show up here.</span></div>`;
  } else {
    body.innerHTML = (displays.length || !searching ? section("Displays", displays, "No displays found.") : "")
      + (phones.length ? section("iPhone and iPad", phones)
        : searching ? "" : `<section><h3>iPhone and iPad</h3>${plugInCard()}</section>`)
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
      const next = sheetCards().flat().find((d) => !d.phone && !(d.id in sheet.thumbs));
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
    const device = deviceById(id);
    if (device) addInput(device);
  }
  render();
}

function openAddMenu(anchorButton) {
  if (state.recording || state.busy) return;
  const menu = $("add-menu");
  // Connected devices of the button's kind that aren't in this profile yet.
  const kind = anchorButton.dataset.kind;
  const items = state.devices.filter((d) => d.kind === kind && !inputFor(d)).map((d) => `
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
  const device = deviceById(item.dataset.add);
  if (!device) return;
  addInput(device);
  render();
}

/** Add a device to the profile, showing it (switched on) straight away. */
function addInput(device) {
  state.profile.inputs.push({
    kind: device.kind, device_id: device.id, device_name: device.name,
    name: null, on: true, audio: false, connected: device.id,
  });
  changeProfile("add_input", { id: device.id });
}

function removeInput(kind, deviceId) {
  if (state.recording) return;
  forgetLive(deviceId);
  // Take the row away straight away; Rust's answer follows.
  state.profile.inputs = state.profile.inputs.filter(
    (i) => !(i.kind === kind && (i.device_id === deviceId || i.connected === deviceId)));
  render();
  changeProfile("forget_input", { kind, deviceId });
}

function onToggle(event) {
  const mode = event.target.closest("select[data-res], select[data-fps]");
  if (mode) return onModeChange(mode);
  const size = event.target.closest("select[data-size]");
  if (size) return setFrameSize(size);
  const audio = event.target.closest("input[data-audio]");
  if (audio) return setAudio(audio.dataset.audio, audio.checked);
  const input = event.target.closest("input[data-id]");
  if (!input || state.recording) return;
  const id = input.dataset.id;
  const on = input.checked;
  if (!on) forgetLive(id);
  // Show the change straight away; Rust's answer follows.
  const device = deviceById(id);
  const existing = inputFor(device);
  if (existing) existing.on = on;
  else state.profile.inputs.push({ kind: device.kind, device_id: id, device_name: device.name, name: null, on, connected: id });
  render();
  changeProfile("set_input", { id, on });
}

function setAudio(id, audio) {
  if (state.recording) return;
  const device = deviceById(id);
  const existing = inputFor(device);
  if (existing) existing.audio = audio;
  // Saving re-applies the profile, which re-opens the input with (or without) audio.
  changeProfile("set_audio", { id, audio });
}

function onSourcesClick(event) {
  const target = event.target;
  const allow = target.closest("[data-allow]");
  if (allow) return allowAccess(allow.dataset.allow);
  const resize = target.closest("[data-allow-resize]");
  if (resize) return allowResize(resize.dataset.allowResize, { settings: true });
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
  const edit = target.closest("[data-rename], [data-describe]");
  if (edit) {
    if (state.recording) return;
    const open = document.querySelector(".name-edit");
    if (open) finishEdit(open, true);
    state.editing = edit.dataset.rename ?? edit.dataset.describe;
    state.editingField = edit.dataset.rename === undefined ? "description" : "name";
    render();
    return;
  }
}

/// Which field an open editor is for: "name" or "description".
function fieldOf(editor) {
  return editor.classList.contains("description-edit") ? "description" : "name";
}

function finishEdit(editor, keep) {
  if (state.editing === null) return;
  const id = editor.dataset.nameFor;
  const field = fieldOf(editor);
  state.editing = null;
  const text = editor.value.trim();
  const device = deviceById(id);
  const before = device && (field === "name" ? nameOf(device) : descriptionOf(device));
  if (keep && device && text !== before) {
    const existing = inputFor(device);
    if (existing) existing[field] = text || null;
    render();
    if (field === "name") changeProfile("set_input", { id, name: text });
    else changeProfile("set_description", { id, text });
  } else {
    render();
  }
}

function onSourcesKey(event) {
  const editor = event.target.closest(".name-edit");
  if (!editor) return;
  if (event.key === "Enter" && !event.isComposing) finishEdit(editor, true);
  if (event.key === "Escape") finishEdit(editor, false);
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
        ? "Stop"
        : "Record";

  if (starting) {
    $("dock-sub").textContent = "Opening devices";
  } else if (stopping) {
    $("dock-sub").textContent = "Finishing files…";
  } else if (state.recording) {
    // The take's own folder once it exists; click to open it.
    const folder = tildePath(state.recordingDir || state.profile.folder);
    $("dock-sub").innerHTML = `<span>Saving ${plural(n, "file")} to</span>
      <button class="dock-folder" data-open-take title="Open this folder" ${state.recordingDir ? "" : "disabled"}>${escapeHtml(folder)}</button>`;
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
  updateDock();
  try {
    await state.chain; // let earlier profile changes land first
    await state.opening; // and devices finish opening
    await invoke("start_recording");
    recordingBegan();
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
    recordingEnded(await invoke("stop_recording"));
  } catch (e) {
    recordingEnded(null, e);
  }
}

function recordingBegan() {
  state.takes = {}; // each take's tracks start empty
  state.recording = true;
  startTimer();
  render(); // shows the track sheet
  ensurePolling();
}

/// With the take's report, or what went wrong.
function recordingEnded(report, error) {
  if (askingToQuit) cancelAsk?.(); // stopped elsewhere: nothing to ask anymore
  state.recording = false;
  state.recordingDir = null;
  stopTimer();
  if (report) showResult(report);
  else showError(error);
  state.busy = false;
  state.takes = {};
  render(); // back to the list of inputs
  resetMeters();
}

let askingToQuit = false;

/// The user wants to quit (Command+Q, the menu bar, or closing the window) in
/// the middle of a recording. Rust leaves it to this question.
async function onQuit() {
  if (askingToQuit) return; // pressed again: the question is already there
  askingToQuit = true;
  const yes = await ask({
    title: "Stop and quit?",
    text: "Tinybooth is still recording. Your files will be saved before it quits.",
    ok: "Stop and quit",
    cancel: "Keep recording",
    danger: true,
    input: false,
  });
  askingToQuit = false;
  if (!yes) return;
  state.busy = true; // finishing the files can take a moment
  updateDock();
  invoke("stop_and_quit").catch((e) => {
    state.busy = false;
    updateDock();
    showError(e);
  });
}

/// How much recording time fits on the disk: a quiet line by the button, or a
/// banner once it's little. Nothing if that isn't known.
function drawDisk(disk) {
  const low = !!disk && disk.level !== "fine";
  const quiet = $("disk");
  quiet.hidden = !disk || low;
  if (!quiet.hidden) quiet.textContent = capitalize(disk.text);

  const warning = $("disk-warning");
  warning.hidden = !low;
  if (!low) return;
  const critical = disk.level === "critical";
  warning.classList.toggle("critical", critical);
  const say = !critical ? `Disk space is running low: ${disk.text}.`
    : `The disk is almost full: ${disk.text}. ${state.recording
      ? "Stop soon, or free up some space." : "Free up some space, or save to another disk."}`;
  if (warning.textContent !== say) warning.textContent = say;
}

// Poll while anything is switched on (health, meters, previews, timer).
function ensurePolling() {
  const wanted = state.recording || selectedDevices().length > 0;
  if (wanted && !state.poll) state.poll = setInterval(pollStatus, POLL_MS);
  if (!wanted && state.poll) {
    clearInterval(state.poll);
    state.poll = null;
    drawDisk(null);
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
      state.recordingDir = status.dir;
      updateDock(); // shows the folder
    }
    // This answer may be from just before the last input was switched off.
    drawDisk(selectedDevices().length ? status.disk : null);
    state.tracks = {};
    for (const track of status.tracks) state.tracks[track.id] = track;
    if (status.recording && state.recording) recordTracks(status.tracks, status.elapsed_ms);
    for (const device of selectedDevices()) updateRow(device, state.tracks[device.id]);
    if (state.recording) drawTracks();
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
    health.querySelector(".health-text").textContent = describeHealth(device, sinceStart(device.id, track));
    health.title = track ? SOUND_TITLES[track.health.sound] || HEALTH_TITLES[level] : "";
  }
  updateSizeNote(device);
  const size = document.querySelector(`[data-window-size="${CSS.escape(device.id)}"]`);
  if (size && size.textContent !== windowSize(device)) size.textContent = windowSize(device);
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
    const device = deviceById(id);
    if (!url || !device || !isOn(device) || !state.previews) return;
    state.previewSeq[id] = seq;
    state.previewUrl[id] = url;
    if (state.recording) addSnapshot(id, url);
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

// ---------------------------------------------------------------- result --
// The window shown when a recording stops: every file with a picture of what
// it holds (from the track sheet), its size, and whether anything was lost.

const RESULT_PIC = { width: 96, height: 54 };

function formatBytes(bytes) {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(bytes < 1e7 ? 1 : 0)} MB`;
  return `${Math.max(1, Math.round(bytes / 1e3))} KB`;
}

/// How a track went: its light, and a few words.
function trackOutcome(t) {
  if (t.error) return { level: "dropping", text: capitalize(t.error) };
  if (t.dropouts) return { level: "struggling", text: `${plural(t.dropouts, "dropout")}, ${formatLost(t.lost_ms)} lost` };
  return { level: "good", text: "Nothing lost" };
}

function formatLost(ms) {
  return ms < 1000 ? `${Math.max(1, Math.round(ms))} ms` : `${(ms / 1000).toFixed(1)} s`;
}

function resultRow(t, i) {
  const { level, text } = trackOutcome(t);
  const name = t.name || t.device_name;
  const size = t.size_bytes && !t.error ? ` · ${formatBytes(t.size_bytes)}` : "";
  const inside = `
      <span class="result-pic">${KIND_ICONS[t.kind]}<canvas data-result-pic="${i}" aria-hidden="true"></canvas></span>
      <span class="result-text">
        <span class="row-name"><span class="input-name">${escapeHtml(name)}</span>${
          t.name ? `<span class="device-name">${escapeHtml(t.device_name)}</span>` : ""}</span>
        ${t.description ? `<span class="result-description">${escapeHtml(t.description)}</span>` : ""}
        <span class="result-file">${escapeHtml(t.file)}${size}</span>
        <span class="result-outcome"><span class="dot ${level}"></span>${escapeHtml(text)}</span>
      </span>`;
  // A failed track has no file worth opening.
  return t.error
    ? `<li><div class="result-row">${inside}</div></li>`
    : `<li><button class="result-row" data-play="${i}" title="Open ${escapeHtml(t.file)}">${inside}
        <span class="result-play"><svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3.5 2.2v7.6L9.8 6z"/></svg>Play</span></button></li>`;
}

/// The last picture of a camera or screen, or the sound of the whole take.
function drawResultPic(canvas, track) {
  const take = state.takes[track.device_id];
  const mic = track.kind === "microphone";
  if (track.error || !take || !(mic ? take.levels.length : take.live)) return; // the icon shows
  const { width, height } = RESULT_PIC;
  const ratio = window.devicePixelRatio || 1;
  canvas.width = width * ratio;
  canvas.height = height * ratio;
  const ctx = canvas.getContext("2d");
  ctx.scale(ratio, ratio);
  const color = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  if (!mic) {
    // Fill the box, cropping what sticks out.
    const { width: w, height: h } = take.live;
    const scale = Math.max(width / w, height / h);
    ctx.drawImage(take.live, (width - w * scale) / 2, (height - h * scale) / 2, w * scale, h * scale);
    return;
  }
  ctx.fillStyle = color("--audio");
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = color("--bar");
  const bars = 17;
  for (let i = 0; i < bars; i++) {
    const from = Math.floor((i / bars) * take.levels.length);
    const to = Math.max(from + 1, Math.floor(((i + 1) / bars) * take.levels.length));
    const level = Math.max(...Array.from(take.levels.slice(from, to), (l) => l || 0), 0);
    const h = 4 + 36 * Math.min(1, level);
    ctx.beginPath();
    ctx.roundRect(6.5 + i * 5, (height - h) / 2, 3, h, 1.5);
    ctx.fill();
  }
}

/// Call before `state.takes` is cleared: the pictures come from it.
function showResult(report) {
  state.lastReport = report;
  const { tracks } = report;
  const files = tracks.filter((t) => !t.error).length;
  const failed = tracks.length - files;
  const lossy = tracks.some((t) => !t.error && t.dropouts);
  const level = failed ? "dropping" : lossy ? "struggling" : "good";
  $("result-badge").className = `result-badge ${level}`;
  $("result-badge").innerHTML = level === "good"
    ? `<svg viewBox="0 0 16 16"><path d="M3.5 8.5l3 3 6-7"/></svg>`
    : `<svg viewBox="0 0 16 16"><path d="M8 3.5v5.5M8 12.3v.2"/></svg>`;
  $("result-title").textContent = !files ? "Nothing was recorded"
    : failed ? `${plural(failed, "track")} failed`
      : lossy ? "Saved, with some data lost" : "Recording saved";
  const bytes = tracks.reduce((sum, t) => sum + (t.error ? 0 : t.size_bytes || 0), 0);
  $("result-summary").textContent = [clock(report.duration_ms), plural(files, "file"), bytes && formatBytes(bytes)]
    .filter(Boolean).join(" · ");
  $("result-files").innerHTML = tracks.map(resultRow).join("");
  $("result-folder").textContent = tildePath(report.dir);
  $("result").hidden = false;
  $("result-files").scrollTop = 0;
  for (const canvas of document.querySelectorAll("[data-result-pic]")) {
    drawResultPic(canvas, tracks[canvas.dataset.resultPic]);
  }
  $("result-done").focus();
}

function closeResult() {
  if ($("result").hidden) return;
  $("result").hidden = true;
  $("record").focus();
}

/// The error banner is behind the result window, so close that first.
function resultError(e) {
  closeResult();
  showError(e);
}

/// Open one of the take's files in its usual app (QuickTime Player on a Mac).
async function playResult(event) {
  const row = event.target.closest("[data-play]");
  if (!row || !state.lastReport) return;
  const { dir, tracks } = state.lastReport;
  try {
    await invoke("reveal", { path: `${dir}/${tracks[row.dataset.play].file}` });
  } catch (e) {
    resultError(e);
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
    state.lastReport = null;
    closeResult();
    $("dock-sub").textContent = "Take moved to the Trash";
  } catch (e) {
    resultError(e);
  }
}

async function revealLast() {
  if (!state.lastReport) return;
  try {
    await invoke("reveal", { path: state.lastReport.dir });
  } catch (e) {
    resultError(e);
  }
}

// ----------------------------------------------------------- phone remote --
// A page Tinybooth serves on the Wi-Fi, to record from a phone: see
// app/src/remote.rs. This is the window with its QR code, and following along
// when the phone starts or stops.

const REMOTE_POLL_MS = 1000;
let remotePoll = null;
let drawnUrl = null; // whose QR code is being shown

async function openRemote() {
  hideError();
  try {
    const remote = await invoke("set_remote", { on: true });
    $("remote").hidden = false;
    drawnUrl = null; // the code forms anew each time
    drawRemote(remote);
    $("remote-done").focus();
    clearInterval(remotePoll);
    remotePoll = setInterval(refreshRemote, REMOTE_POLL_MS);
  } catch (e) {
    showError(e);
  }
}

/// Only closes the window; the remote stays on.
function closeRemote() {
  $("remote").hidden = true;
  qrArt.stop();
}

async function turnOffRemote() {
  closeRemote();
  clearInterval(remotePoll);
  try {
    drawRemote(await invoke("set_remote", { on: false }));
  } catch (e) {
    showError(e);
  }
}

async function refreshRemote() {
  try {
    const remote = await invoke("remote_state");
    if (!remote.on) clearInterval(remotePoll);
    drawRemote(remote);
  } catch {
    /* ask again in a second */
  }
}

function drawRemote({ on, url, qr, connected }) {
  const button = $("remote-button");
  button.classList.toggle("on", on);
  button.classList.toggle("connected", connected);
  button.title = !on ? "Record from your phone" : connected ? "Phone connected" : "Phone remote is on";
  const status = !url ? "This Mac isn't on a network. Connect it to Wi-Fi first."
    : connected ? "Phone connected" : "Waiting for a phone…";
  if ($("remote-status-text").textContent !== status) $("remote-status-text").textContent = status;
  $("remote-status").classList.toggle("connected", connected && !!url);
  $("remote-status").classList.toggle("offline", !url);
  $("remote-code").hidden = !url;
  $("remote-address").hidden = !url;
  qrArt.connected(connected);
  if (!url || $("remote").hidden) {
    drawnUrl = null;
    return qrArt.stop();
  }
  if (drawnUrl === url) return;
  drawnUrl = $("remote-url").textContent = url;
  qrArt.show($("remote-code"), qr);
}

async function copyRemoteUrl() {
  try {
    await navigator.clipboard.writeText($("remote-url").textContent);
    $("remote-copy").textContent = "Copied";
    setTimeout(() => { $("remote-copy").textContent = "Copy"; }, 1500);
  } catch {
    getSelection().selectAllChildren($("remote-url")); // to copy by hand
  }
}

/// Someone pressed the button outside this window (on the phone, in the menu
/// bar, or with the shortcut); Rust is already doing the work.
function onRemote({ kind, report, error }) {
  if (kind === "starting" || kind === "finishing") {
    const editor = document.querySelector(".name-edit");
    if (editor) finishEdit(editor, true);
    hideError();
    closeResult();
    state.busy = true;
    updateDock();
  } else if (kind === "recording") {
    closeRemote();
    closeScreenSheet();
    state.busy = false;
    recordingBegan();
  } else if (kind === "saved") {
    recordingEnded(report);
  } else if (state.recording) {
    recordingEnded(null, error);
  } else {
    closeRemote(); // the error is behind these
    closeScreenSheet();
    state.busy = false;
    showError(error);
    updateDock();
  }
}

/// Mention the shortcut that works in every application.
async function showShortcut() {
  const { label, available } = await invoke("shortcut");
  $("record").title = "Start or stop with the space bar" + (available
    ? `, or ${label} from any app`
    : `. The shortcut for other apps, ${label}, is taken by another app`);
}

// ------------------------------------------------------------------ setup --

async function init() {
  applyTheme(load("theme", "auto"));
  const sources = $("sources");
  sources.addEventListener("change", onToggle);
  sources.addEventListener("click", onSourcesClick);
  sources.addEventListener("keydown", onSourcesKey);
  // Going from one field straight to another: leaving the first would redraw
  // the row and lose the click, so the click itself saves it.
  sources.addEventListener("mousedown", (e) => {
    if (document.querySelector(".name-edit") && e.target.closest("[data-rename], [data-describe]")) e.preventDefault();
  });
  // Leaving the name or description field saves it.
  sources.addEventListener("focusout", (e) => {
    const editor = e.target.closest(".name-edit");
    if (editor && !redrawing) finishEdit(editor, true);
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
  $("result-close").addEventListener("click", closeResult);
  $("result-done").addEventListener("click", closeResult);
  $("result-files").addEventListener("click", playResult);
  $("dock-sub").addEventListener("click", (e) => {
    if (e.target.closest("[data-open-take]") && state.recordingDir) {
      invoke("reveal", { path: state.recordingDir }).catch(showError);
    }
  });
  $("reveal").addEventListener("click", revealLast);
  $("delete-take").addEventListener("click", deleteLast);
  $("remote-button").addEventListener("click", openRemote);
  $("remote-help").addEventListener("click", () => {
    const open = $("remote-tips").hidden;
    $("remote-tips").hidden = !open;
    $("remote-help").setAttribute("aria-expanded", String(open));
    if (open) $("remote-tips").scrollIntoView({ block: "nearest" });
  });
  $("remote-done").addEventListener("click", closeRemote);
  $("remote-off").addEventListener("click", turnOffRemote);
  $("remote-copy").addEventListener("click", copyRemoteUrl);
  tauri.event?.listen("remote", (e) => onRemote(e.payload));
  tauri.event?.listen("quit", onQuit);
  showShortcut().catch(() => {}); // only a tooltip
  if (!/Mac/.test(navigator.platform)) $("reveal").textContent = "Show folder";

  // Space bar starts/stops recording (unless typing or a button has focus).
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      closeMenu();
      closeAddMenu();
      closeScreenSheet();
      closeResult();
      closeRemote();
    }
    const typing = e.target instanceof HTMLButtonElement || e.target instanceof HTMLInputElement
      || e.target instanceof HTMLSelectElement;
    if (e.code === "Space" && !typing && $("dialog").hidden && $("screen-sheet").hidden
      && $("result").hidden && $("remote").hidden) {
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
    applyProfile(state.profile);
    await refreshResize();
  } catch (e) {
    showError(e);
    render();
  }
}

init();
