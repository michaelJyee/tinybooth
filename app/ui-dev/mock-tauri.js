// A stand-in for the Tauri bridge so the UI can be developed in any browser,
// without building the Rust app. Used by tools/preview-ui.sh.
//
// URL hash options (combine with &):
//   #select=fake-cam-0,fake-mic-1   pre-select devices
//   #record                         start recording right after loading
//   #saved                          record ~1.5 s, then stop (shows the result card)
//   #error                          make start fail with a permission error
"use strict";
(() => {
  const opts = new URLSearchParams(location.hash.slice(1));
  const devices = [
    ["fake-cam-0", "camera", 0, "Built-in Camera", "1920x1080"],
    ["fake-cam-1", "camera", 1, "USB Camera A", "1920x1080"],
    ["fake-cam-2", "camera", 2, "USB Camera B", "1920x1080"],
    ["fake-mic-0", "microphone", 0, "Built-in Microphone", "48 kHz · 1 ch"],
    ["fake-mic-1", "microphone", 1, "USB Microphone A", "48 kHz · 1 ch"],
    ["fake-mic-2", "microphone", 2, "USB Microphone B", "48 kHz · 1 ch"],
    ["fake-screen-0", "screen", 0, "Built-in Display", "3024x1964"],
  ].map(([id, kind, index, name, detail]) => ({
    id, kind, name, detail,
    label: ({ camera: "cam", microphone: "mic", screen: "screen" })[kind] + index,
  }));

  if (opts.has("select")) {
    localStorage.setItem("tinybooth.selected", JSON.stringify(opts.get("select").split(",")));
  }

  let session = null;
  const commands = {
    list_devices: () => devices,
    default_folder: () => "/Users/you/Movies/Tinybooth",
    start_recording: ({ ids }) => {
      if (opts.has("error")) {
        throw "camera access is denied. Open System Settings → Privacy & Security → Camera, allow the app you run Tinybooth from, then restart it.";
      }
      session = { ids, started: Date.now() - (opts.has("record") ? 83000 : 0) };
      return "/Users/you/Movies/Tinybooth/2026-12-28_14-30-05";
    },
    status: () => session ? {
      recording: true,
      elapsed_ms: Date.now() - session.started,
      tracks: devices.filter((d) => session.ids.includes(d.id)).map((d) => ({
        label: d.label, kind: d.kind, name: d.name,
        meter: d.kind === "microphone" ? 0.35 + Math.random() * 0.4 : null,
      })),
    } : { recording: false, elapsed_ms: 0, tracks: [] },
    stop_recording: () => {
      const chosen = devices.filter((d) => session.ids.includes(d.id));
      const report = {
        dir: "/Users/you/Movies/Tinybooth/2026-12-28_14-30-05",
        duration_ms: Date.now() - session.started,
        problems: [],
        tracks: chosen.map((d) => ({
          label: d.label,
          file: `${d.label}-${d.name.toLowerCase().replace(/[^a-z0-9]+/g, "-")}.${d.kind === "microphone" ? "wav" : "mov"}`,
        })),
      };
      session = null;
      return report;
    },
    reveal: () => null,
  };

  window.__TAURI__ = {
    core: {
      invoke: async (cmd, args) => {
        await new Promise((r) => setTimeout(r, 30));
        if (!commands[cmd]) throw `unknown command ${cmd}`;
        return commands[cmd](args || {});
      },
    },
    dialog: { open: async () => "/Users/you/Desktop/Podcast" },
  };

  if (opts.has("record") || opts.has("saved") || opts.has("error")) {
    window.addEventListener("load", () => setTimeout(() => {
      document.getElementById("record").click();
      if (opts.has("saved")) setTimeout(() => document.getElementById("record").click(), 1500);
    }, 400));
  }
})();
