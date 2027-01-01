// The phone remote's page. Served by app/src/remote.rs, which also lists the
// requests it can make.
//
// It asks the Mac for its status a few times a second and shows exactly that:
// "Recording" only ever comes from the Mac, never from the button having been
// tapped. `view` says which state we're in, `screenFor` what that state shows,
// and `draw` puts it on the page.
"use strict";

const KEY = location.hash.slice(1); // from the QR code
const POLL_MS = 400;
const TIMEOUT_MS = 2500;
const LOST_AFTER = 2; // failed requests in a row
const HOLD_MS = 1500; // how long to hold Stop (as in remote.css)
const TAPPED_MS = 10000; // how long "Can't hold?" is offered after a short tap
const SAVED_MS = 8000; // how long "Saved" shows
const SETTLE_MS = 600; // a button that just became "Record" isn't pressed yet

const $ = (id) => document.getElementById(id);

const state = {
  status: null, // the Mac's latest answer
  at: 0, // when that came
  seen: null, // the latest answer ever, for "Last seen"
  failures: 0,
  expired: !KEY,
  pending: null, // "start" or "stop", from a tap until a status from after it
  sent: false, // whether the Mac has had that tap
  missed: false, // the last tap didn't get through
  done: null, // the take whose result has been seen
  doneTimer: null,
  hold: null, // { timer } while Stop is held down
  tapped: null, // a timer, after a tap too short to stop
  shown: null, // the state on the page, and since when
  shownAt: 0,
};

// ----------------------------------------------------------- talking to it --

async function ask(path, body) {
  const giveUp = new AbortController();
  const timer = setTimeout(() => giveUp.abort(), TIMEOUT_MS);
  try {
    const answer = await fetch(path, {
      method: body ? "POST" : "GET",
      headers: { "x-tinybooth-key": KEY, ...(body && { "content-type": "application/json" }) },
      body: body && JSON.stringify(body),
      cache: "no-store",
      signal: giveUp.signal,
    });
    if (answer.status === 401) state.expired = true;
    const text = await answer.text();
    return { ok: answer.ok, code: answer.status, data: text ? JSON.parse(text) : null };
  } finally {
    clearTimeout(timer);
  }
}

let polling = false;
let next = null;

async function poll() {
  clearTimeout(next);
  if (polling || document.hidden || state.expired) return;
  polling = true;
  const { sent } = state; // a status asked for before that says nothing about the tap
  try {
    const { ok, data } = await ask("/api/status");
    if (ok) {
      // How a take ended before this page was opened is old news.
      if (!state.seen && data.phase === "idle") state.done = data.take;
      state.status = state.seen = data;
      state.at = performance.now();
      state.failures = 0;
      if (sent) state.pending = null;
    } else {
      state.failures += 1;
    }
  } catch {
    state.failures += 1;
  }
  polling = false;
  draw();
  next = setTimeout(poll, POLL_MS);
}

async function press(what) {
  forgetPress();
  state.missed = false;
  state.pending = what;
  state.sent = false;
  draw();
  try {
    // `take` makes sure this can't start or stop a later recording by mistake.
    const { ok, code } = await ask(`/api/${what}`, { take: state.status.take });
    // 409: someone beat us to it (say, on the Mac). The status will tell.
    state.missed = !ok && code !== 409;
  } catch {
    state.missed = true;
  }
  state.sent = true;
  poll();
}

// ------------------------------------------------------------ what to show --

function view() {
  if (state.expired) return "expired";
  if (state.failures >= LOST_AFTER) return state.seen ? "lost" : "connecting";
  if (!state.status) return "connecting";
  if (state.pending === "start") return "starting";
  if (state.pending === "stop") return "finishing";
  const { phase, take, last, inputs } = state.status;
  if (phase !== "idle") return phase;
  if (last && take !== state.done) return last.error ? "failed" : "saved";
  return inputs.length ? "ready" : "empty";
}

const GOOD = (size) => `<svg width="${size}" height="${size}" viewBox="0 0 16 16" aria-hidden="true" style="flex:none"><circle cx="8" cy="8" r="8" fill="var(--good)"/><path d="M4.6 8.3 7 10.7l4.5-5" fill="none" stroke="var(--surface)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>`;
const BAD = (size) => `<svg width="${size}" height="${size}" viewBox="0 0 16 16" aria-hidden="true" style="flex:none"><path d="M8 1.2 15.4 14.4H.6z" fill="var(--warn)" stroke="var(--warn)" stroke-width="1.2" stroke-linejoin="round"/><path d="M8 5.8v4M8 12v.1" stroke="#1c1c1f" stroke-width="1.7" stroke-linecap="round"/></svg>`;
const SPINNER = (size) => `<svg class="spin" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke-width="2.6" stroke-linecap="round" aria-hidden="true" style="flex:none"><circle cx="12" cy="12" r="9.5" stroke="var(--line)"/><path d="M12 2.5a9.5 9.5 0 0 1 9.5 9.5" stroke="currentColor"/></svg>`;
const NO_WIFI = (size) => `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="flex:none"><path d="M2.5 9.2A14 14 0 0 1 8 6M12.5 5a14 14 0 0 1 9 4.2M5.8 12.8a9 9 0 0 1 4-2.2M15 11a9 9 0 0 1 3.2 1.8M9.2 16.2a4.2 4.2 0 0 1 5.6 0M12 19.5v.1M4 3l16 18"/></svg>`;
const QR = `<svg width="52" height="52" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true" style="flex:none"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><path d="M14 14h3v3M21 14v.1M21 18v3h-3M14 21v-.1"/></svg>`;
const MARK = `<span class="mark" aria-hidden="true"></span>`;

/// What a state shows. `title` and `lines` are plain text; `press` is what the
/// button does (none: it's disabled).
function screenFor(now) {
  const { last } = state.status || {};
  switch (now) {
    case "connecting":
      return {
        icon: SPINNER(44), title: "Connecting…",
        lines: [state.failures >= LOST_AFTER ? "Can’t find your Mac. Are both on the same Wi-Fi?" : "Looking for your Mac"],
        button: "record", label: `${MARK}<span>Record</span>`,
      };
    case "ready":
      return { title: "Ready", time: true, ...lowDisk(), button: "record", label: `${MARK}<span>Record</span>`, press: "start" };
    case "empty":
      return {
        title: "Nothing to record", lines: ["Turn on an input on your Mac"],
        button: "record", label: `${MARK}<span>Record</span>`,
      };
    case "starting":
      return { title: "Starting…", time: "dim", label: `${SPINNER(28)}<span>Waiting for Mac</span>` };
    case "recording": {
      const label = state.hold ? "Keep holding…" : state.tapped ? "Hold to stop" : "Stop";
      return {
        look: "is-rec", dot: true, title: "Recording", time: true, warn: warning(), ...lowDisk(),
        button: state.hold ? "stop is-holding" : "stop", label: `${MARK}<span>${label}</span>`, press: "stop",
        hint: state.hold ? "Let go to keep recording"
          : state.tapped ? `<button class="alt" data-stop-now>Can’t hold? Tap here to stop</button>` : "Hold to stop",
      };
    }
    case "finishing":
      return { title: "Saving files…", time: "dim", label: `${SPINNER(28)}<span>Saving…</span>` };
    case "saved": {
      const fine = !last.failed && !last.lossy;
      const lines = [duration(last.duration_ms), `${plural(last.files, "file")} on your Mac`];
      if (last.failed) lines.push(`${plural(last.failed, "input")} couldn’t be saved`);
      if (last.lossy) lines.push("Some data was lost");
      return {
        look: "is-saved", icon: fine ? GOOD(48) : BAD(44), title: last.files ? "Saved" : "Nothing was saved", lines: [lines],
        button: "blue", label: "<span>Done</span>", press: "done",
      };
    }
    case "failed":
      return {
        look: "is-failed", icon: BAD(44), title: last.started ? "Couldn’t finish" : "Couldn’t start", lines: [sentence(last.error)],
        ...(last.started
          ? { button: "blue", label: "<span>Done</span>", press: "done", hint: "Check the recording on your Mac" }
          : { button: "record", label: `${MARK}<span>Try again</span>`, press: "start", hint: "Nothing was recorded" }),
      };
    case "lost": {
      const lines = ["Can’t reach your Mac. If it was recording, it’s still recording."];
      if (state.seen.phase === "recording") lines.push(`Last seen: recording at ${clock(state.seen.elapsed_ms || 0)}`);
      return {
        look: "is-unknown", icon: NO_WIFI(48), title: "Status unknown", lines,
        button: "blue", label: "<span>Try now</span>", press: "retry", hint: "Reconnecting by itself…",
      };
    }
    default: // expired
      return { look: "is-wide", icon: QR, title: "Link expired", lines: ["Scan the new code on your Mac"], alone: true };
  }
}

/// What's wrong with an input, in a few words, or "".
function problemOf({ kind, available, health, problem }) {
  if (!available) return "Not available";
  if (health !== "struggling" && health !== "dropping") return "";
  if (problem === "data lost") return kind === "microphone" ? "Dropping audio" : "Dropping video";
  return sentence((problem || "having trouble").replace(/ \(.*\)$/, "")); // the details don't fit
}

function warning() {
  const bad = state.status.inputs.filter(problemOf);
  if (bad.length === 0) return "";
  if (bad.length > 1) return `${bad.length} inputs have a problem`;
  const problem = problemOf(bad[0]);
  const said = problem.charAt(0).toLowerCase() + problem.slice(1);
  return problem.startsWith("Dropping") ? `${bad[0].name} is ${said}` : `${bad[0].name}: ${said}`;
}

/// The warning if little recording time is left on the Mac's disk. An input
/// that has a problem goes first (see `warning`), unless the disk is almost full.
function lowDisk() {
  const { disk } = state.status;
  if (disk?.level === "critical") return { warn: `Your Mac’s disk is almost full: ${disk.text}`, urgent: true };
  if (disk?.level !== "low" || (state.status.phase === "recording" && warning())) return {};
  return { warn: `Low disk space on your Mac: ${disk.text}` };
}

/// "30 fps · 24 Mb/s"
function flow({ kind, rate, bits_per_second: bits }) {
  const parts = [];
  if (kind === "camera" && rate != null) parts.push(`${Math.round(rate)} fps`);
  if (bits >= 1e6) parts.push(`${(bits / 1e6).toFixed(bits >= 1e7 ? 0 : 1)} Mb/s`);
  else if (bits) parts.push(`${Math.round(bits / 1e3)} kb/s`);
  return parts.join(" · ");
}

function elapsed(now) {
  const { status } = state;
  if (now === "ready" || now === "starting") return 0;
  if (now === "finishing" && status.elapsed_ms == null) return state.lastElapsed || 0;
  if (status.elapsed_ms == null) return 0;
  return state.lastElapsed = status.elapsed_ms + (now === "recording" ? performance.now() - state.at : 0);
}

function clock(ms) {
  const s = Math.floor(ms / 1000);
  return [s / 3600, (s / 60) % 60, s % 60].map((n) => String(Math.floor(n)).padStart(2, "0")).join(":");
}

/// "1 hr 2 min 47 sec"
function duration(ms) {
  const s = Math.floor(ms / 1000);
  const [h, m] = [Math.floor(s / 3600), Math.floor(s / 60) % 60];
  return `${h ? `${h} hr ` : ""}${h || m ? `${m} min ` : ""}${s % 60} sec`;
}

const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
const sentence = (text) => text.charAt(0).toUpperCase() + text.slice(1);

function escapeHtml(text) {
  return String(text ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  })[c]);
}

// ----------------------------------------------------------------- drawing --

/// Only when it changed, so that spinners don't jump.
function setHtml(element, html) {
  if (element.drawn === html) return;
  element.drawn = html;
  element.innerHTML = html;
}

function draw() {
  const now = view();
  if (now !== "recording") forgetPress();
  if (now !== state.shown) {
    state.shown = now;
    state.shownAt = performance.now();
    clearTimeout(state.doneTimer);
    if (now === "saved") state.doneTimer = setTimeout(done, SAVED_MS);
  }
  const s = screenFor(now);
  const lines = (s.lines || []).map((l) => [l].flat().map(escapeHtml).join("<br>"));

  setHtml($("profile"), escapeHtml(now === "expired" ? "" : state.seen?.profile));
  setHtml($("conn"), now === "expired" ? ""
    : now === "lost" ? `${NO_WIFI(16)}<span>Not connected</span>`
      : now === "connecting" ? `${SPINNER(14)}<span>Connecting…</span>`
        : `${GOOD(14)}<span>Connected</span>`);

  $("panel").className = `panel ${s.look || ""}`;
  setHtml($("panel"), (s.icon ? `<div class="ico">${s.icon}</div>` : "")
    + `<h2 class="word">${s.dot ? `<span class="dot" aria-hidden="true"></span>` : ""}<span>${escapeHtml(s.title)}</span></h2>`
    + (s.time ? `<div class="time ${s.time === "dim" ? "is-dim" : ""}" id="time" role="timer"></div>` : "")
    + lines.map((l) => `<p class="sub">${l}</p>`).join(""));
  drawTime();

  $("side").classList.toggle("is-empty", !!s.alone);
  $("warn").classList.toggle("is-urgent", !!s.urgent);
  setHtml($("warn"), s.warn ? `${BAD(24)}<span>${escapeHtml(s.warn)}</span>` : "");
  drawInputs(["connecting", "lost", "expired", "empty"].includes(now) ? [] : state.status.inputs);

  const button = $("button");
  button.className = `btn ${s.button || ""}`;
  button.disabled = !s.press;
  if (now === "recording") button.setAttribute("aria-label", "Stop recording");
  else button.removeAttribute("aria-label");
  setHtml(button, s.label || "");
  const missed = state.missed && (now === "ready" || (now === "recording" && !state.hold && !state.tapped));
  setHtml($("hint"), missed ? "That didn’t get through. Try again." : s.hint || "");

  const say = [s.title, ...(s.lines || []).flat(), s.warn].filter(Boolean).join(". ");
  if ($("say").textContent !== say) $("say").textContent = say;
}

function drawTime() {
  const time = $("time");
  if (time) time.textContent = clock(elapsed(state.shown));
}

function drawInputs(inputs) {
  const list = $("inputs");
  list.classList.toggle("is-long", inputs.length > 5);
  while (list.children.length > inputs.length) list.lastChild.remove();
  inputs.forEach((input, i) => {
    const row = list.children[i] || list.appendChild(document.createElement("li"));
    const problem = problemOf(input);
    const good = !problem && input.health === "good";
    row.className = problem ? "is-bad" : "";
    setHtml(row, `${problem ? BAD(16) : good ? GOOD(16) : SPINNER(16)}
      <span class="name">${escapeHtml(input.name)}<span class="sr">, ${problem ? "problem" : good ? "working" : "starting"}</span></span>
      <span class="note">${escapeHtml(problem || flow(input))}</span>`);
  });
}

// --------------------------------------------------------------- the button --

function done() {
  state.done = state.status?.take ?? state.done;
  draw();
}

/// Forget a held or tapped Stop.
function forgetPress() {
  clearInterval(state.hold?.timer);
  clearTimeout(state.tapped);
  state.hold = state.tapped = null;
}

function letGo() {
  if (!state.hold) return;
  forgetPress();
  offerTap();
}

function offerTap() {
  clearTimeout(state.tapped);
  state.tapped = setTimeout(() => { state.tapped = null; draw(); }, TAPPED_MS);
  draw();
}

let downIn = null; // the state in which the finger came down

const button = $("button");
button.addEventListener("pointerdown", (event) => {
  downIn = state.shown;
  if (state.shown !== "recording" || event.button || state.hold) return;
  forgetPress();
  const until = performance.now() + HOLD_MS;
  state.hold = {
    timer: setInterval(() => { if (performance.now() >= until) press("stop"); }, 50),
  };
  draw();
});
for (const type of ["pointerup", "pointercancel", "pointerleave"]) button.addEventListener(type, letGo);
button.addEventListener("contextmenu", (event) => event.preventDefault());

button.addEventListener("click", (event) => {
  const now = state.shown;
  // The button changed under the finger (say, Stop was held until it became
  // Done): that press wasn't meant for what it says now. `detail` is 0 for a
  // keyboard, which has no finger to come down.
  if (event.detail && downIn !== now) return;
  const action = screenFor(now).press;
  if (action === "start" && performance.now() - state.shownAt > SETTLE_MS) press("start");
  if (action === "stop") offerTap();
  if (action === "done") done();
  if (action === "retry") poll();
});
$("hint").addEventListener("click", (event) => {
  if (event.target.closest("[data-stop-now]") && state.shown === "recording") press("stop");
});

// ------------------------------------------------------------------- setup --

document.addEventListener("visibilitychange", () => {
  forgetPress();
  if (document.hidden) return;
  // The phone was unlocked, or Safari is in front again: what's shown is old.
  state.status = null;
  state.failures = 0;
  draw();
  poll();
});
// Scanning a new code can reuse this tab: only the part after # changes.
window.addEventListener("hashchange", () => location.reload());

setInterval(() => { if (state.shown === "recording") drawTime(); }, 200);
draw();
poll();
