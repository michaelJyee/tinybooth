// A stand-in for the Tauri bridge so the UI can be developed in any browser,
// without building the Rust app. Used by tools/preview-ui.sh.
//
// URL hash options (combine with &):
//   #select=fake-cam-0,fake-mic-1   pre-select devices
//   #record                         start recording right after loading
//   #saved                          record ~1.5 s, then stop (shows the result card)
//   #error                          make start fail with a permission error
//
// Like TINYBOOTH_FAKE=1, cam2 shows "struggling" (yellow) and mic2 "dropping" (red).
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
  let armed = [];
  let previews = true;
  const seq = {};

  // A moving test card per camera, standing in for a live picture.
  const COLORS = [[70, 110, 220], [60, 170, 110], [200, 120, 60]];
  function testCard(device) {
    const canvas = document.createElement("canvas");
    canvas.width = 320;
    canvas.height = 180;
    const g = canvas.getContext("2d");
    const [r, gr, b] = COLORS[device.label.slice(3) % COLORS.length];
    const t = Date.now() / 1000;
    const grad = g.createLinearGradient(0, 0, 320, 180);
    grad.addColorStop(0, `rgb(${r},${gr},${b})`);
    grad.addColorStop(1, `rgb(${r / 2},${gr / 2},${b / 2})`);
    g.fillStyle = grad;
    g.fillRect(0, 0, 320, 180);
    g.fillStyle = "rgba(255,255,255,0.85)";
    g.beginPath();
    g.arc(160 + Math.sin(t) * 90, 90 + Math.cos(t * 1.3) * 40, 22, 0, Math.PI * 2);
    g.fill();
    g.font = "600 18px -apple-system, sans-serif";
    g.fillText(device.name, 14, 166);
    return canvas.toDataURL("image/jpeg", 0.7);
  }

  function health(d) {
    const recording = session && session.ids.includes(d.id);
    const level = d.id === "fake-cam-2" ? "struggling" : d.id === "fake-mic-2" ? "dropping" : "good";
    const expected = d.kind === "camera" ? 30 : d.kind === "microphone" ? 48000 : null;
    const bits = d.kind === "microphone" ? 1536000
      : recording ? (d.kind === "camera" ? 7.5e6 : 11e6) + Math.random() * 1e6 : null;
    return {
      level,
      rate: expected && (level === "struggling" ? expected * 0.7 : expected),
      expected_rate: expected,
      bits_per_second: bits,
      dropouts: level === "dropping" ? 3 : 0,
      lost_ms: level === "dropping" ? 99 : 0,
      reason: level === "struggling" ? "running slow (21 of 30/s)" : level === "dropping" ? "data lost" : null,
    };
  }

  const commands = {
    list_devices: () => devices,
    default_folder: () => "/Users/you/Movies/Tinybooth",
    select_devices: async ({ ids }) => {
      await new Promise((r) => setTimeout(r, 300)); // cameras take a moment to open
      armed = ids;
      return [];
    },
    set_previews: ({ on }) => { previews = on; return null; },
    preview: ({ id }) => {
      const d = devices.find((x) => x.id === id);
      return previews && d && d.kind === "camera" && armed.includes(id) ? testCard(d) : null;
    },
    start_recording: ({ ids }) => {
      if (opts.has("error")) {
        throw "camera access is denied. Open System Settings → Privacy & Security → Camera, allow the app you run Tinybooth from, then restart it.";
      }
      armed = ids;
      session = { ids, started: Date.now() - (opts.has("record") ? 83000 : 0) };
      return "/Users/you/Movies/Tinybooth/2026-12-28_14-30-05";
    },
    status: () => ({
      recording: !!session,
      busy: false,
      elapsed_ms: session ? Date.now() - session.started : 0,
      tracks: devices.filter((d) => armed.includes(d.id)).map((d) => {
        if (d.kind === "camera" && previews) seq[d.id] = (seq[d.id] || 0) + 1;
        return {
          id: d.id, label: d.label, kind: d.kind, name: d.name,
          meter: d.kind === "microphone" ? 0.35 + Math.random() * 0.4 : null,
          health: health(d),
          preview_seq: d.kind === "camera" && previews ? seq[d.id] : null,
        };
      }),
    }),
    stop_recording: () => {
      const chosen = devices.filter((d) => session.ids.includes(d.id));
      const report = {
        dir: "/Users/you/Movies/Tinybooth/2026-12-28_14-30-05",
        duration_ms: Date.now() - session.started,
        problems: [],
        tracks: chosen.map((d) => ({
          label: d.label,
          dropouts: d.id === "fake-mic-2" ? 3 : 0,
          lost_ms: d.id === "fake-mic-2" ? 99 : 0,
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
