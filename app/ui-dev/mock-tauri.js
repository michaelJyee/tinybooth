// A stand-in for the Tauri bridge so the UI can be developed in any browser,
// without building the Rust app. Used by tools/preview-ui.sh.
//
// URL hash options (combine with &):
//   #select=fake-cam-0,fake-mic-1   pre-select devices (in the "Default" profile)
//   #podcast                        start in a "Podcast" profile with named inputs
//                                   and one unplugged camera
//   #hero                           with #podcast: also records a screen, and nothing
//                                   hiccups (for the README picture)
//   #delete                         record, stop, then press "Delete take"
//   #add                            open the "Add Camera" menu
//   #noperm                         macOS hasn't allowed screen recording
//   #sizes                          a "Tutorial" profile with a wide and a tall window
//                                   (for the README picture); #sizes=own: only Safari,
//                                   with no size chosen yet
//   #noresize                       the user said no to resizing windows (the button
//                                   "Allow access…" allows it)
//   #bars                           windows can't take the size chosen for them
//   #replugged                      with #podcast: cam1 has another id than the saved one
//                                   (for the list only: recording still wants the saved id)
//   #slow=8000                      devices take 8 s to open
//   #menu                           open the profile menu after loading
//   #record                         start recording right after loading
//   #fast=20                        recordings run 20 times as fast (to fill the tracks)
//   #saved                          record ~4 s, then stop (shows the result)
//   #phone                          an iPhone and an iPad are plugged in
//   #intro                          play the intro (#intro=1200: stand still at 1.2 s)
//   #noshortcut                     another app has the shortcut
//   #remote                         open the "Phone remote" window (a pretend address);
//                                   #remote=connected: with a phone
//   #sound=no_sound                 the built-in microphone is silent (or #sound=too_loud)
//   #dark                           switch to dark mode
//   #disk=low, #disk=critical       little recording time left on the disk
//   #failed                         with #saved: one track failed
//   #error                          make start fail with a permission error
//
// Like TINYBOOTH_FAKE=1, cam2 shows "struggling" (yellow) and mic2 "dropping" (red).
"use strict";
(() => {
  const opts = new URLSearchParams(location.hash.slice(1));
  if (opts.has("intro")) document.getElementById("intro").dataset.time = opts.get("intro");
  else document.getElementById("intro").remove();
  const devices = [
    ["fake-cam-0", "camera", 0, "Built-in Camera", "1920x1080"],
    ["fake-cam-1", "camera", 1, "USB Camera A", "1920x1080"],
    ["fake-cam-2", "camera", 2, "USB Camera B", "1920x1080"],
    ["fake-mic-0", "microphone", 0, "Built-in Microphone", "48 kHz · 1 ch"],
    ["fake-mic-1", "microphone", 1, "USB Microphone A", "48 kHz · 1 ch"],
    ["fake-mic-2", "microphone", 2, "USB Microphone B", "48 kHz · 1 ch"],
    ["fake-screen-0", "screen", 0, "Built-in Display", "3024x1964"],
    ["fake-screen-1", "screen", 1, "External Display", "3840x2160"],
    // Open applications and their windows, like ScreenCaptureKit lists them.
    ["app:com.apple.Keynote", "screen", 2, "Keynote", "1 window", "Keynote"],
    ["win:com.apple.Keynote:11", "screen", 3, "Keynote \u2014 Episode slides", "1440×900", "Keynote", "Episode slides"],
    ["app:com.apple.Notes", "screen", 4, "Notes", "1 window", "Notes"],
    ["win:com.apple.Notes:21", "screen", 5, "Notes \u2014 Questions", "1100×760", "Notes", "Questions"],
    ["app:com.apple.Safari", "screen", 6, "Safari", "3 windows", "Safari"],
    ["win:com.apple.Safari:31", "screen", 7, "Safari \u2014 Show notes", "1512×949", "Safari", "Show notes"],
    ["win:com.apple.Safari:32", "screen", 8, "Safari \u2014 Guest bio", "1280×800", "Safari", "Guest bio"],
    ["win:com.apple.Safari:33", "screen", 9, "Safari \u2014 Sponsor page", "1280×800", "Safari", "Sponsor page"],
    ["app:us.zoom.xos", "screen", 10, "zoom.us", "2 windows", "zoom.us"],
    ["win:us.zoom.xos:41", "screen", 11, "zoom.us \u2014 Meeting", "1600×1000", "zoom.us", "Meeting"],
    ["win:us.zoom.xos:42", "screen", 12, "zoom.us \u2014 Chat", "420×700", "zoom.us", "Chat"],
    // Listed once plugged in.
    ["phone:fake", "screen", 13, "My iPhone", "Plugged in"],
    ["phone:fake-pad", "screen", 14, "My iPad", "Plugged in"],
  ].map(([id, kind, index, name, detail, app = null, window = null]) => ({
    id, kind, name, detail, app, window,
    phone: id.startsWith("phone:"),
    has_audio: id === "fake-cam-1" || kind === "screen",
    modes: kind !== "camera" ? [] : [
      [3840, 2160, [30, 25, 24]], [1920, 1440, [30]], [1920, 1080, [60, 30, 25, 24]],
      [1080, 1920, [30]], [1280, 720, [60, 30]], [640, 480, [30]],
    ].flatMap(([width, height, rates]) => rates.map((fps) => ({ width, height, fps }))),
    // Zoom doesn't let others resize its windows.
    sizes: !app || app === "zoom.us" ? [] : [[1920, 1080], [1280, 720], [1080, 1920], [1080, 1080], [1440, 1080]]
      .map(([width, height]) => ({ width, height })),
    label: ({ camera: "cam", microphone: "mic", screen: "screen" })[kind] + index,
  }));

  // Profiles, kept in memory (Rust keeps them in JSON files).
  const profiles = {
    Default: { name: "Default", folder: "/Users/you/Movies/Tinybooth", inputs: [] },
  };
  let active = "Default";
  if (opts.has("select")) {
    profiles.Default.inputs = opts.get("select").split(",").map((id) => {
      const d = devices.find((x) => x.id === id);
      return { kind: d.kind, device_id: id, device_name: d.name, name: null, on: true };
    });
  }
  if (opts.has("podcast")) {
    const input = (id, name, on = true) => {
      const d = devices.find((x) => x.id === id);
      return { kind: d.kind, device_id: id, device_name: d.name, name, on };
    };
    profiles.Podcast = {
      name: "Podcast",
      folder: "/Users/you/Movies/Podcast",
      inputs: [
        { ...input("fake-cam-0", "Host"), mode: { width: 3840, height: 2160, fps: 30 } },
        { ...input("fake-cam-1", "Guest"), audio: true }, input("fake-mic-0", "Host"),
        input("fake-mic-1", "Guest"), input("fake-mic-2", "Room", false),
        { kind: "camera", device_id: "gone", device_name: "Old Webcam", name: "Wide shot", on: false },
      ],
    };
    // #described: with descriptions.
    if (opts.has("described")) {
      const say = ["Close-up of the host", "Wide shot of the host and guest", "The host's lapel mic", "The guest's own microphone"];
      say.forEach((text, i) => { profiles.Podcast.inputs[i].description = text; });
    }
    if (opts.has("replugged")) profiles.Podcast.inputs[1].device_id = "old-port";
    if (opts.has("hero")) {
      profiles.Podcast.inputs[1].audio = false;
      profiles.Podcast.inputs.push(input("fake-screen-0", "Slides"));
    }
    profiles["Screen tutorial"] = { name: "Screen tutorial", folder: "/Users/you/Movies/Tutorials", inputs: [] };
    active = "Podcast";
  }
  if (opts.has("sizes")) {
    const input = (id, name, more) => {
      const d = devices.find((x) => x.id === id);
      return { kind: d.kind, device_id: id, device_name: d.name, name, on: true, ...more };
    };
    profiles.Tutorial = {
      name: "Tutorial",
      folder: "/Users/you/Movies/Tutorial",
      inputs: [
        input("fake-mic-0", "Voice"),
        input("app:com.apple.Keynote", "Slides", { size: { width: 1920, height: 1080 } }),
        input("app:com.apple.Safari", "Phone version", { size: { width: 1080, height: 1920 } }),
      ],
    };
    if (opts.get("sizes") === "own") {
      profiles.Tutorial.inputs = [input("fake-mic-0", "Voice"), input("app:com.apple.Safari", "Web page")];
    }
    active = "Tutorial";
  }
  const slugify = (name) => name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "device";
  const view = () => {
    const p = profiles[active];
    return {
      name: p.name,
      folder: p.folder,
      all: Object.keys(profiles).sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase())),
      inputs: p.inputs.map((i) => {
        const d = devices.find((x) => x.id === i.device_id)
          || devices.find((x) => x.kind === i.kind && x.name === i.device_name); // replugged
        const file = d && `${d.label}-${slugify(i.name || d.name)}.${d.kind === "microphone" ? "wav" : "mov"}`;
        return { ...i, connected: d ? d.id : null, file: file || null };
      }),
    };
  };
  const taken = (name) => Object.keys(profiles).some((n) => n.toLowerCase() === name.toLowerCase());
  const tidy = () => {}; // Inputs stay in the profile until removed.

  window.mockDisk = { // the tests change it
    low: { level: "low", text: "about 25 min left" },
    critical: { level: "critical", text: "about 3 min left" },
  }[opts.get("disk")] || { level: "fine", text: "about 9 h left" };
  let session = null;
  const speed = Number(opts.get("fast")) || 1;
  const elapsed = () => (Date.now() - session.started) * speed;
  let armed = [];
  let previews = true;
  const seq = {};

  // Drawn scenes standing in for live pictures: see scenes.js.
  const picture = window.previewScene;

  // A level that comes and goes like someone talking.
  function speech(d) {
    const sound = d.id === "fake-mic-0" && opts.get("sound");
    if (sound) return sound === "too_loud" ? 1 : 0;
    const t = Date.now() / 1000 + Number(d.label.slice(3)) * 4;
    const talking = Math.max(0, Math.sin(t * 0.9) + 0.5 * Math.sin(t * 0.37));
    return Math.min(1, talking * (0.5 + Math.random() * 0.3) + Math.random() * 0.08);
  }

  function health(d) {
    const recording = session && session.ids.includes(d.id);
    // fake-cam-1 hiccups for 2 s out of every 12 while recording (for the marks on its track).
    const hiccup = recording && !opts.has("hero") && d.id === "fake-cam-1" && (Date.now() / 1000) % 12 < 2;
    const level = d.id === "fake-cam-2" ? "struggling" : d.id === "fake-mic-2" ? "dropping"
      : hiccup ? "dropping" : "good";
    const sound = d.id === "fake-mic-0" ? opts.get("sound") : null;
    const expected = d.kind === "camera" ? 30 : d.kind === "microphone" ? 48000 : null;
    let bits = d.kind === "microphone" ? 1536000
      : recording ? (d.kind === "camera" ? 7.5e6 : 11e6) + Math.random() * 1e6 : null;
    if (hiccup) bits *= 0.35;
    return {
      level: sound ? "struggling" : level,
      sound,
      rate: expected && (level === "struggling" ? expected * 0.7 : expected),
      expected_rate: expected,
      max_rate: d.kind === "screen" ? 30 : null,
      bits_per_second: bits,
      dropouts: level === "dropping" ? 3 : 0,
      lost_ms: level === "dropping" ? 99 : 0,
      reason: sound ? sound.replace("_", " ") : level === "struggling" ? "running slow (21 of 30/s)" : level === "dropping" ? "data lost" : null,
    };
  }

  // The code for that address.
  const qrRows = [
    "#######   #     ##  ##  # #######",
    "#     # ###  ##   #  #  # #     #",
    "# ### # #### #       # #  # ### #",
    "# ### # # #      # ####   # ### #",
    "# ### #   ###  #  ### ### # ### #",
    "#     #   ####  #   #     #     #",
    "####### # # # # # # # # # #######",
    "        ##    #   #     #        ",
    "#     # #  ### ######    ##  ### ",
    "##  #    # ##  ##  ## ####  #### ",
    " # #### ### #  ####         # #  ",
    " # #   #  # # #   ##  # ####### #",
    "# # # ###  ######     ##  ##    #",
    " # ###       ## # ## #### ## ####",
    " #### ## ######  #    # #  ### # ",
    " #   #   ##  ###  # # # ### # # #",
    "  ## ##  # #### #####      ###  #",
    "# # #  # #### ##   #  #####  ####",
    "#  # ##   ## # ## ## # ## #  ####",
    " #  ## #####       #   #   ##### ",
    "##  ####   #   # #  #  # # ### # ",
    "##  #  # ###    # ###  ##  ##    ",
    "#  ## # #   # ## #  ##  # #   ## ",
    "#  #    ## ## ### ### ## #    # #",
    "######### ######  ##  #######  # ",
    "        ## # ###  ##    #   # ###",
    "#######    #   ##    #### # # #  ",
    "#     #   #  # ## ###   #   # # #",
    "# ### #   ## ### #  #   ###### # ",
    "# ### #   #  # ##### ##     #  ##",
    "# ### #     ####   ##  ##  ## ###",
    "#     #   #  #  #  ##    #  ###  ",
    "####### # ##   # ## #  ### ##  # ",
  ];
  let remoteOn = false;
  window.mockResizeAsks = []; // for the tests
  window.mockPhones = opts.has("phone"); // the tests plug them in later
  let resizeAllowed = !opts.has("noresize");
  const mayResize = () => (resizeAllowed ? "granted" : "denied");
  // How the window of an application fits the size chosen for it.
  const windowShape = (d) => {
    const size = profiles[active].inputs.find((i) => i.device_id === d.id)?.size;
    if (!d.app) return null;
    const fills = !size || (resizeAllowed && !opts.has("bars"));
    return { ...(size && fills ? size : { width: 3200, height: 2000 }), fills, refused: !fills && opts.has("bars") };
  };
  const remoteView = () => (remoteOn ? {
    on: true,
    url: "http://192.168.1.23:8466/#0123456789abcdef0123456789abcdef",
    qr: qrRows,
    connected: opts.get("remote") === "connected" || !!window.mockPhone,
  } : { on: false, url: null, qr: null, connected: false });

  const commands = {
    set_remote: ({ on }) => { remoteOn = on; return remoteView(); },
    remote_state: remoteView,
    shortcut: () => ({ label: "⌃⌥⌘R", available: !opts.has("noshortcut") }),
    list_devices: () => devices.filter((d) => !d.phone || window.mockPhones),
    select_devices: async ({ ids }) => {
      await new Promise((r) => setTimeout(r, Number(opts.get("slow")) || 300)); // cameras take a moment to open
      armed = ids;
      window.mockOpened = (window.mockOpened || 0) + 1; // for the tests
      return [];
    },
    set_previews: ({ on }) => { previews = on; return null; },
    screen_thumbnail: ({ id }) => {
      const d = devices.find((x) => x.id === id);
      return d && d.kind === "screen" ? picture(d) : null;
    },
    // Pretend icons for some apps; the others show their letter.
    app_icon: ({ id }) => {
      const colors = { "app:com.apple.Safari": "#1e88e5", "app:com.apple.Keynote": "#f59e0b", "app:us.zoom.xos": "#2d8cff" };
      const color = colors[id];
      if (!color) return null;
      const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect x="4" y="4" width="56" height="56" rx="13" fill="${color}"/><circle cx="32" cy="32" r="14" fill="none" stroke="#fff" stroke-width="5"/></svg>`;
      return `data:image/svg+xml,${encodeURIComponent(svg)}`;
    },
    preview: ({ id }) => {
      const d = devices.find((x) => x.id === id);
      return previews && d && d.kind !== "microphone" && armed.includes(id)
        ? picture({ ...d, size: resizeAllowed && profiles[active].inputs.find((i) => i.device_id === id)?.size })
        : null;
    },
    profiles_state: () => view(),
    switch_profile: ({ name }) => { active = name; return view(); },
    create_profile: ({ name, duplicate }) => {
      if (taken(name)) throw `a profile called “${name}” already exists`;
      const from = profiles[active];
      profiles[name] = duplicate
        ? { ...structuredClone(from), name }
        : { name, folder: "/Users/you/Movies/Tinybooth", inputs: [] };
      active = name;
      return view();
    },
    rename_profile: ({ name }) => {
      if (name.toLowerCase() !== active.toLowerCase() && taken(name)) throw `a profile called “${name}” already exists`;
      profiles[name] = { ...profiles[active], name };
      if (name !== active) delete profiles[active];
      active = name;
      return view();
    },
    delete_profile: () => {
      delete profiles[active];
      active = Object.keys(profiles).sort()[0];
      if (!active) {
        active = "Default";
        profiles.Default = { name: "Default", folder: "/Users/you/Movies/Tinybooth", inputs: [] };
      }
      return view();
    },
    set_input: ({ id, on, name }) => {
      const p = profiles[active];
      const d = devices.find((x) => x.id === id);
      let input = p.inputs.find((i) => i.device_id === id);
      if (!input) {
        input = { kind: d.kind, device_id: id, device_name: d.name, name: null, on: false };
        p.inputs.push(input);
      }
      if (on !== undefined && on !== null) input.on = on;
      if (name !== undefined && name !== null) input.name = name.trim() || null;
      tidy(p);
      return view();
    },
    set_description: ({ id, text }) => {
      const input = profiles[active].inputs.find((i) => i.device_id === id);
      if (input) input.description = text.trim() || null;
      return view();
    },
    // #noperm: macOS hasn't allowed the screen yet.
    permissions: () => ({
      camera: "granted",
      microphone: "granted",
      screen: opts.has("noperm") ? "denied" : "granted",
    }),
    resize_permissions: ({ ids }) => Object.fromEntries(ids.map((id) => [id, mayResize()])),
    // Allowed from "System Settings" once that has been opened.
    allow_resize: ({ settings }) => {
      window.mockResizeAsks.push(settings);
      const answer = mayResize();
      resizeAllowed ||= settings;
      return answer;
    },
    set_frame_size: ({ id, size }) => {
      const input = profiles[active].inputs.find((i) => i.device_id === id);
      if (input) input.size = size;
      return view();
    },
    allow_access: ({ kind }) => (opts.has("noperm") && kind === "screen" ? "denied" : "granted"),
    set_camera_mode: ({ id, mode }) => {
      const input = profiles[active].inputs.find((i) => i.device_id === id);
      if (input) input.mode = mode;
      return view();
    },
    add_input: ({ id }) => {
      const p = profiles[active];
      const d = devices.find((x) => x.id === id);
      const input = p.inputs.find((i) => i.device_id === id);
      if (input) input.on = true;
      else p.inputs.push({ kind: d.kind, device_id: id, device_name: d.name, name: null, on: true });
      return view();
    },
    set_audio: ({ id, audio }) => {
      const p = profiles[active];
      const d = devices.find((x) => x.id === id);
      let input = p.inputs.find((i) => i.device_id === id);
      if (!input) {
        input = { kind: d.kind, device_id: id, device_name: d.name, name: null, on: false };
        p.inputs.push(input);
      }
      input.audio = audio;
      tidy(p);
      return view();
    },
    forget_input: ({ kind, deviceId }) => {
      const p = profiles[active];
      const connected = view().inputs.map((i) => i.connected);
      p.inputs = p.inputs.filter((i, n) => !(i.kind === kind && (i.device_id === deviceId || connected[n] === deviceId)));
      return view();
    },
    set_folder: ({ folder }) => { profiles[active].folder = folder; return view(); },
    start_recording: () => {
      const p = profiles[active];
      const missing = p.inputs.filter((i) => i.on && !devices.some((d) => d.id === i.device_id));
      if (missing.length) throw `input ${missing.map((i) => i.device_name).join(", ")} is not connected`;
      const ids = p.inputs.filter((i) => i.on).map((i) => i.device_id);
      if (opts.has("error")) {
        throw "camera access is denied. Open System Settings → Privacy & Security → Camera, allow the app you run Tinybooth from, then restart it.";
      }
      armed = ids;
      session = { ids, started: Date.now() };
      return "/Users/you/Movies/Tinybooth/recording_1";
    },
    status: () => ({
      recording: !!session,
      busy: false,
      dir: session ? `${profiles[active].folder}/recording_1` : null,
      elapsed_ms: session ? elapsed() : 0,
      disk: armed.length ? window.mockDisk : null,
      tracks: devices.filter((d) => armed.includes(d.id)).map((d) => {
        if (d.kind !== "microphone" && previews) seq[d.id] = (seq[d.id] || 0) + 1;
        return {
          id: d.id, label: d.label, kind: d.kind, name: d.name,
          meter: d.kind === "microphone" ? speech(d) : null,
          health: health(d),
          preview_seq: d.kind !== "microphone" && previews ? seq[d.id] : null,
          window: windowShape(d),
        };
      }),
    }),
    stop_recording: () => {
      const chosen = devices.filter((d) => session.ids.includes(d.id));
      const report = {
        dir: `${profiles[active].folder}/recording_1`,
        duration_ms: elapsed(),
        problems: [],
        tracks: chosen.map((d) => ({
          label: d.label,
          kind: d.kind,
          device_id: d.id,
          device_name: d.name,
          // #failed: the first camera's track couldn't be saved.
          error: opts.has("failed") && d.id === "fake-cam-0" ? "the camera was unplugged" : undefined,
          size_bytes: Math.round((elapsed() / 1000) * (d.kind === "microphone" ? 192000 : d.kind === "camera" ? 1e6 : 1.4e6)),
          name: profiles[active].inputs.find((i) => i.device_id === d.id)?.name || null,
          description: profiles[active].inputs.find((i) => i.device_id === d.id)?.description || null,
          dropouts: d.id === "fake-mic-2" ? 3 : 0,
          lost_ms: d.id === "fake-mic-2" ? 99 : 0,
          file: `${d.label}-${slugify(profiles[active].inputs.find((i) => i.device_id === d.id)?.name || d.name)}.${d.kind === "microphone" ? "wav" : "mov"}`,
        })),
      };
      session = null;
      return report;
    },
    stop_and_quit: () => { window.mockQuits = (window.mockQuits || 0) + 1; }, // for the tests
    reveal: () => null,
    delete_take: () => null,
  };

  const listeners = [];
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, args) => {
        await new Promise((r) => setTimeout(r, 30));
        if (!commands[cmd]) throw `unknown command ${cmd}`;
        return commands[cmd](args || {});
      },
    },
    dialog: { open: async () => "/Users/you/Desktop/Podcast" },
    event: { listen: async (name, handler) => { listeners.push([name, handler]); } },
  };
  // Pretend the Rust side sent an event (used by app/ui-tests).
  window.mockEmit = (name, payload) => {
    for (const [to, handler] of listeners) if (to === name) handler({ payload });
  };

  // #rename: name cam2 "Wide" through the inline editor, then start renaming mic2.
  if (opts.has("rename")) {
    window.addEventListener("load", () => setTimeout(() => {
      document.querySelector('[data-rename="fake-cam-2"]').click();
      const field = document.querySelector(".name-edit");
      field.value = "Wide";
      field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      setTimeout(() => document.querySelector('[data-rename="fake-mic-2"]').click(), 300);
    }, 500));
  }
  // #add: open the "Add Camera" menu.
  if (opts.has("add")) {
    window.addEventListener("load", () => setTimeout(() => {
      document.querySelector("[data-action=add]").click();
    }, 500));
  }
  // #addscreen: open the "Add screen capture" dialog; #addscreen-pick also
  // ticks the external display, the iPhone and Safari; #addscreen-done adds them, with
  // Safari's "Show notes" window chosen.
  if (opts.has("addscreen") || opts.has("addscreen-pick") || opts.has("addscreen-done")) {
    window.addEventListener("load", () => setTimeout(() => {
      document.querySelector("[data-action=add][data-kind=screen]").click();
      if (opts.has("addscreen-pick") || opts.has("addscreen-done")) {
        setTimeout(() => {
          document.querySelector('[data-pick="fake-screen-1"]').click();
          document.querySelector('[data-pick="app:com.apple.Safari"]').click();
          document.querySelector('[data-pick="phone:fake"]')?.click(); // with #phone
          document.getElementById("sheet-body").scrollTop = 0;
          if (opts.has("addscreen-done")) {
            const select = document.querySelector('[data-window-of="app:com.apple.Safari"]');
            select.value = "win:com.apple.Safari:31";
            select.dispatchEvent(new Event("change", { bubbles: true }));
            document.getElementById("sheet-add").click();
          }
        }, 300);
      }
    }, 500));
  }
  // #renamecam: start renaming the switched-on camera "Guest" (cam1).
  if (opts.has("renamecam")) {
    window.addEventListener("load", () => setTimeout(() => {
      document.querySelector('[data-rename="fake-cam-1"]').click();
    }, 500));
  }
  // #dialog: open the "New profile" dialog.
  if (opts.has("dialog")) {
    window.addEventListener("load", () => setTimeout(() => {
      document.getElementById("profile-button").click();
      document.querySelector('[data-menu="new"]').click();
    }, 500));
  }
  if (opts.has("remote")) {
    window.addEventListener("load", () => setTimeout(() => document.getElementById("remote-button").click(), 500));
  }
  // #dark: click the light/dark switch if it isn't dark already.
  if (opts.has("dark")) {
    window.addEventListener("load", () => setTimeout(() => {
      const toggle = document.getElementById("theme");
      if (toggle.getAttribute("aria-checked") !== "true") toggle.click();
    }, 200));
  }
  if (opts.has("menu")) {
    window.addEventListener("load", () => setTimeout(() => document.getElementById("profile-button").click(), 500));
  }
  if (opts.has("record") || opts.has("saved") || opts.has("error") || opts.has("delete")) {
    window.addEventListener("load", () => setTimeout(() => {
      document.getElementById("record").click();
      if (opts.has("saved") || opts.has("delete")) setTimeout(() => document.getElementById("record").click(), 4000);
      // #delete: after saving, press "Delete take" to show the confirmation.
      if (opts.has("delete")) setTimeout(() => document.getElementById("delete-take").click(), 4500);
    }, 400));
  }
})();
