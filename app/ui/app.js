// Tinybooth window logic. Plain JavaScript, no build step.
//
// Talks to Rust through `invoke(command, args)`; see app/src/main.rs for the
// list of commands. Selected devices, the output folder and the preview
// setting are remembered between launches in localStorage.
//
// Switching a device on opens it right away (`select_devices`), so while it
// is on the window shows its health light, data rate, level meter (mics) and
// a small preview (cameras). `status` is polled a few times a second for that;
// preview images are only fetched when a new one is available.

"use strict";

const tauri = window.__TAURI__;
const invoke = tauri.core.invoke;

const KINDS = [
  { kind: "camera", title: "Cameras" },
  { kind: "microphone", title: "Microphones" },
  { kind: "screen", title: "Screens" },
];

const POLL_MS = 125;

const HEALTH_TITLES = {
  good: "Healthy: all data is arriving",
  struggling: "Struggling: data is arriving slowly or late",
  dropping: "Dropping: data was lost in the last few seconds",
  unknown: "Starting…",
};

const state = {
  devices: [],
  selected: new Set(load("selected", [])),
  folder: load("folder", null),
  previews: load("previews", true),
  recording: false,
  busy: false,
  lastDir: null,
  poll: null,
  polling: false,
  // Device switching runs one request at a time, in order.
  selectChain: Promise.resolve(),
  selecting: 0,
  // Latest per-device status and preview, so re-rendering doesn't flicker.
  tracks: {},
  previewSeq: {},
  previewUrl: {},
  previewLoading: new Set(),
};

const $ = (id) => document.getElementById(id);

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

// "30 fps · 8.1 Mb/s · 2 drops" — what a switched-on device is doing.
function describeHealth(device, track) {
  if (!track) return state.selecting ? "Opening…" : "Couldn't open";
  const h = track.health;
  const parts = [];
  if (h.reason) parts.push(capitalize(h.reason));
  else if (h.rate != null && device.kind === "camera") parts.push(`${Math.round(h.rate)} fps`);
  else if (h.rate != null && device.kind === "microphone") parts.push(`${(h.rate / 1000).toFixed(1)} kHz`);
  if (h.bits_per_second) parts.push(formatBits(h.bits_per_second));
  if (h.dropouts) parts.push(plural(h.dropouts, "drop"));
  if (parts.length === 0) parts.push(h.level === "unknown" ? "Starting…" : (device.detail || "Ready"));
  return parts.join(" · ");
}

function healthLevel(track) {
  if (!track) return state.selecting ? "unknown" : "dropping";
  return track.health.level;
}

function showError(message) {
  // Rust error messages start lowercase; capitalize for display.
  const text = String(message);
  $("banner-text").textContent = text.charAt(0).toUpperCase() + text.slice(1);
  $("banner").hidden = false;
}

function hideError() {
  $("banner").hidden = true;
}

// ---------------------------------------------------------------- devices --

async function refreshDevices() {
  if (state.recording) return;
  const button = $("refresh");
  button.classList.add("spinning");
  try {
    state.devices = await invoke("list_devices");
    // Forget selections for devices that are gone.
    const ids = new Set(state.devices.map((d) => d.id));
    state.selected = new Set([...state.selected].filter((id) => ids.has(id)));
    render();
    syncSelection();
  } catch (e) {
    showError(e);
  } finally {
    button.classList.remove("spinning");
  }
}

function selectedDevices() {
  return state.devices.filter((d) => state.selected.has(d.id));
}

function render() {
  const main = $("sources");
  if (state.devices.length === 0) {
    main.innerHTML = `<p class="empty">No cameras, microphones or screens found.</p>`;
    updateDock();
    return;
  }
  main.innerHTML = KINDS.map(({ kind, title }) => {
    const devices = state.devices.filter((d) => d.kind === kind);
    if (devices.length === 0) return "";
    const anyOn = devices.some((d) => state.selected.has(d.id));
    const rows = devices.map((d) => {
      const on = state.selected.has(d.id);
      const meter = kind === "microphone"
        ? `<div class="meter"><div class="meter-fill" data-meter="${escapeHtml(d.id)}"></div></div>`
        : "";
      const detail = on
        ? `<span class="health" data-health="${escapeHtml(d.id)}">
             <span class="dot ${healthLevel(state.tracks[d.id])}"></span>
             <span class="health-text">${escapeHtml(describeHealth(d, state.tracks[d.id]))}</span>
           </span>`
        : escapeHtml(d.detail || "");
      const url = state.previewUrl[d.id];
      const preview = on && kind === "camera" && state.previews
        ? `<div class="preview ${url ? "" : "waiting"}"><img data-preview="${escapeHtml(d.id)}" alt="" ${url ? `src="${url}"` : ""}></div>`
        : "";
      return `
        <label class="row ${on ? "on" : "off"}">
          <input type="checkbox" data-id="${escapeHtml(d.id)}" ${on ? "checked" : ""}>
          <span class="switch"></span>
          <span class="live-dot"></span>
          <span class="row-text">
            <div class="row-name">${escapeHtml(d.name)}</div>
            <div class="row-detail">${detail}</div>
            ${preview}
          </span>
          ${meter}
          <span class="tag">${escapeHtml(d.label)}</span>
        </label>`;
    }).join("");
    const extra = kind === "camera" && devices.some((d) => state.selected.has(d.id))
      ? `<button class="link small" data-action="previews">${state.previews ? "Hide previews" : "Show previews"}</button>`
      : "";
    return `
      <section class="group ${anyOn ? "" : "idle-only"}">
        <h2><span>${title}</span>${extra}</h2>
        <div class="card">${rows}</div>
      </section>`;
  }).join("");
  updateDock();
}

function onToggle(event) {
  const input = event.target.closest("input[data-id]");
  if (!input || state.recording) return;
  const id = input.dataset.id;
  if (input.checked) state.selected.add(id);
  else {
    state.selected.delete(id);
    delete state.tracks[id];
    delete state.previewUrl[id];
    delete state.previewSeq[id];
  }
  save("selected", [...state.selected]);
  render();
  syncSelection();
}

// Open the switched-on devices (for preview + health) and close the others.
function syncSelection() {
  const ids = [...state.selected].filter((id) => state.devices.some((d) => d.id === id));
  state.selecting += 1;
  state.selectChain = state.selectChain.then(async () => {
    try {
      const problems = await invoke("select_devices", { ids });
      if (problems.length) showError(problems.join("\n"));
    } catch (e) {
      showError(e);
    } finally {
      state.selecting -= 1;
    }
  });
  ensurePolling();
  return state.selectChain;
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

function currentFolder() {
  return state.folder;
}

function renderFolder() {
  const path = currentFolder();
  $("folder-path").textContent = path ? tildePath(path) : "…";
  $("folder").title = path || "";
}

async function chooseFolder() {
  if (state.recording) return;
  try {
    const picked = await tauri.dialog.open({
      directory: true,
      multiple: false,
      defaultPath: currentFolder() || undefined,
      title: "Save recordings in…",
    });
    if (typeof picked === "string" && picked) {
      state.folder = picked;
      save("folder", picked);
      renderFolder();
    }
  } catch (e) {
    showError(e);
  }
}

// -------------------------------------------------------------- recording --

function updateDock() {
  const n = selectedDevices().length;
  const record = $("record");
  document.body.classList.toggle("recording", state.recording);
  document.body.classList.toggle("busy", state.busy);
  record.disabled = state.busy || (!state.recording && n === 0);
  record.setAttribute("aria-label", state.recording ? "Stop recording" : "Start recording");
  $("refresh").disabled = state.recording;
  $("folder").disabled = state.recording;

  if (state.recording) {
    $("dock-sub").textContent = `Recording ${plural(n, "source")}`;
  } else if (state.busy) {
    $("dock-main").textContent = "Finishing files…";
    $("dock-sub").textContent = "Almost done";
  } else if (n === 0) {
    $("dock-main").textContent = "Select sources";
    $("dock-sub").textContent = "Each one is saved to its own file";
  } else {
    $("dock-main").textContent = "Record";
    $("dock-sub").textContent = `${plural(n, "source")} → ${n === 1 ? "1 file" : n + " files"}`;
  }
}

async function toggleRecording() {
  if (state.busy) return;
  hideError();
  if (state.recording) return stop();
  return start();
}

async function start() {
  const ids = selectedDevices().map((d) => d.id);
  if (ids.length === 0) return;
  state.busy = true;
  $("saved").hidden = true;
  $("dock-main").textContent = "Starting…";
  $("dock-sub").textContent = "Opening devices";
  updateDock();
  try {
    await state.selectChain; // devices are usually open already
    await invoke("start_recording", { ids, folder: currentFolder() || "" });
    state.recording = true;
    $("dock-main").textContent = clock(0);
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
  state.recording = false;
  updateDock();
  try {
    const report = await invoke("stop_recording");
    showSaved(report);
  } catch (e) {
    showError(e);
  } finally {
    state.busy = false;
    updateDock();
    resetMeters();
  }
}

// Poll while anything is switched on (health, meters, previews, timer).
function ensurePolling() {
  const wanted = state.recording || state.selected.size > 0;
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
    if (status.recording && state.recording) $("dock-main").textContent = clock(status.elapsed_ms);
    state.tracks = {};
    for (const track of status.tracks) state.tracks[track.id] = track;
    for (const device of state.devices) {
      if (state.selected.has(device.id)) updateRow(device, state.tracks[device.id]);
    }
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
    if (!url || !state.selected.has(id) || !state.previews) return;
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
  $("sources").addEventListener("change", onToggle);
  $("sources").addEventListener("click", (e) => {
    if (e.target.closest("[data-action=previews]")) togglePreviews();
  });
  $("record").addEventListener("click", toggleRecording);
  $("refresh").addEventListener("click", refreshDevices);
  $("folder").addEventListener("click", chooseFolder);
  $("banner-close").addEventListener("click", hideError);
  $("saved-close").addEventListener("click", () => { $("saved").hidden = true; });
  $("reveal").addEventListener("click", revealLast);
  if (!/Mac/.test(navigator.platform)) $("reveal").textContent = "Show folder";

  // Space bar starts/stops recording (unless a button has focus).
  document.addEventListener("keydown", (e) => {
    if (e.code === "Space" && !(e.target instanceof HTMLButtonElement) && !(e.target instanceof HTMLInputElement)) {
      e.preventDefault();
      toggleRecording();
    }
  });
  // Devices may have been plugged in while the window was in the background.
  window.addEventListener("focus", refreshDevices);

  if (!state.folder) {
    try {
      state.folder = await invoke("default_folder");
    } catch {
      state.folder = null;
    }
  }
  renderFolder();
  if (!state.previews) invoke("set_previews", { on: false }).catch(() => {});
  await refreshDevices();
}

init();
