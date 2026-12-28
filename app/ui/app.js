// Tinybooth window logic. Plain JavaScript, no build step.
//
// Talks to Rust through `invoke(command, args)`; see app/src/main.rs for the
// list of commands. Selected devices and the output folder are remembered
// between launches in localStorage.

"use strict";

const tauri = window.__TAURI__;
const invoke = tauri.core.invoke;

const KINDS = [
  { kind: "camera", title: "Cameras" },
  { kind: "microphone", title: "Microphones" },
  { kind: "screen", title: "Screens" },
];

const state = {
  devices: [],
  selected: new Set(load("selected", [])),
  folder: load("folder", null),
  recording: false,
  busy: false,
  lastDir: null,
  poll: null,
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
        ? `<div class="meter"><div class="meter-fill" data-meter="${escapeHtml(d.label)}"></div></div>`
        : "";
      return `
        <label class="row ${on ? "on" : "off"}">
          <input type="checkbox" data-id="${escapeHtml(d.id)}" ${on ? "checked" : ""}>
          <span class="switch"></span>
          <span class="live-dot"></span>
          <span class="row-text">
            <div class="row-name">${escapeHtml(d.name)}</div>
            <div class="row-detail">${escapeHtml(d.detail || "")}</div>
          </span>
          ${meter}
          <span class="tag">${escapeHtml(d.label)}</span>
        </label>`;
    }).join("");
    return `
      <section class="group ${anyOn ? "" : "idle-only"}">
        <h2>${title}</h2>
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
  else state.selected.delete(id);
  save("selected", [...state.selected]);
  render();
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
    await invoke("start_recording", { ids, folder: currentFolder() || "" });
    state.recording = true;
    $("dock-main").textContent = clock(0);
    state.poll = setInterval(pollStatus, 100);
  } catch (e) {
    showError(e);
  } finally {
    state.busy = false;
    updateDock();
  }
}

async function stop() {
  clearInterval(state.poll);
  state.poll = null;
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

async function pollStatus() {
  try {
    const status = await invoke("status");
    if (!status.recording) return;
    $("dock-main").textContent = clock(status.elapsed_ms);
    for (const track of status.tracks) {
      if (track.meter === null || track.meter === undefined) continue;
      const fill = document.querySelector(`[data-meter="${CSS.escape(track.label)}"]`);
      if (!fill) continue;
      fill.style.width = `${Math.round(track.meter * 100)}%`;
      fill.classList.toggle("hot", track.meter > 0.95);
    }
  } catch {
    /* a missed status update is harmless */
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
  await refreshDevices();
}

init();
