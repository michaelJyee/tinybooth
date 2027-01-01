# How Tinybooth works

This guide is for someone who wants to understand or change Tinybooth and has
**never written Rust before**. It explains how the pieces fit together, and
introduces each Rust idea the first time the code uses it. You don't need to
read a Rust book first.

Contents:

1. [The big picture](#1-the-big-picture)
2. [Rust in fifteen minutes (only what this project uses)](#2-rust-in-fifteen-minutes)
3. [The crates, one by one](#3-the-crates-one-by-one)
4. [What happens when you press record](#4-what-happens-when-you-press-record)
5. [Keeping tracks in sync](#5-keeping-tracks-in-sync)
6. [Health and previews](#6-health-and-previews)
7. [Threads: who runs where](#7-threads-who-runs-where)
8. [Files and crash safety](#8-files-and-crash-safety)
9. [How it's tested](#9-how-its-tested)
10. [Common changes, step by step](#10-common-changes-step-by-step)
11. [Glossary](#11-glossary)

---

## 1. The big picture

Tinybooth records several **sources** (cameras, microphones, screens) at the
same time and writes **each one to its own file**. Everything is organised
around one rule:

> **The core knows *what* a recording is. Backends know *how* to talk to
> hardware.**

```
              ┌─────────────────────┐   ┌─────────────────────────┐
  people ───► │ Desktop app (app/)  │   │ Command line (cli/)     │
              │ HTML/CSS/JS + Tauri │   │ `tinybooth record ...`  │
              └──────────┬──────────┘   └────────────┬────────────┘
                         │      both use a `Studio`  │
                         ▼                           ▼
              ┌──────────────────────────────────────────────────┐
              │ tinybooth-core                                    │
              │ Studio · Session · Clock · Manifest · Selection   │
              │ defines the Backend + Source traits ("plugs")     │
              └──────────────────────┬───────────────────────────┘
                                     │ calls through the traits
             ┌───────────────────────┼────────────────────────┐
             ▼                       ▼                        ▼
   ┌──────────────────┐   ┌──────────────────────┐   ┌──────────────────┐
   │ tinybooth-macos  │   │ tinybooth-audio      │   │ FakeBackend       │
   │ cameras, screens │   │ microphones (any OS) │   │ (tests, demo)     │
   │ AVFoundation,    │   │ cpal → WAV           │   │ writes text files │
   │ ScreenCaptureKit │   │                      │   │                   │
   └──────────────────┘   └──────────────────────┘   └──────────────────┘
```

`tinybooth-platform` is a tiny crate that picks the right backends for the
operating system you're on, so the app and the CLI always agree.

Why this shape?

- **Testable.** The core can be tested with a fake backend: no camera, no
  permissions, runs anywhere. Almost all the logic (naming, folders, starting
  and stopping everything together, error cleanup, sync offsets) lives in
  the core, so almost all the logic is tested.
- **Portable.** Supporting Windows means writing one new backend crate. The
  core, CLI and app don't change.
- **Small native code.** The platform crates only translate between the
  core's simple traits and Apple's APIs.

---

## 2. Rust in fifteen minutes

Only the parts you'll see in this codebase, in the order you'll meet them.

### Crates, workspaces and modules

A **crate** is a Rust package: a library or a program. This repository is a
**workspace**: several crates that build together. The root `Cargo.toml`
lists them; each crate has its own `Cargo.toml` (name, dependencies) and a
`src/` folder.

- `src/lib.rs` is the entry point of a library crate.
- `src/main.rs` is the entry point of a program.
- `mod session;` in `lib.rs` means "include `src/session.rs` as the module
  `session`". `pub` makes something visible outside its module.
- `use tinybooth_core::Studio;` is an import. Crate names with `-` become
  `_` in code.

Common commands:

```sh
cargo build                 # compile
cargo run -p tinybooth-cli -- devices   # run a program; args after `--`
cargo test                  # run tests
cargo doc --open            # browse the API docs generated from /// comments
```

### Structs, enums and `impl`

```rust
pub struct DeviceInfo {          // like a class with only data
    pub id: String,
    pub kind: DeviceKind,
    pub index: usize,            // usize = unsigned integer
    pub name: String,
    pub detail: Option<String>,  // either Some(text) or None
}

pub enum DeviceKind { Camera, Microphone, Screen }   // one of a fixed set

impl DeviceInfo {                // methods for DeviceInfo
    pub fn label(&self) -> String { format!("{}{}", self.kind.short(), self.index) }
}
```

`&self` means the method *borrows* the value (reads it without taking it).
`match` is a `switch` that makes you handle every case:

```rust
match kind {
    DeviceKind::Camera => "cam",
    DeviceKind::Microphone => "mic",
    DeviceKind::Screen => "screen",
}
```

`#[derive(Debug, Clone, Serialize)]` above a type auto-generates code: Debug
printing, `.clone()`, and JSON conversion (through the `serde` library).

### Traits: the "plugs" of this project

A **trait** is an interface: a list of methods a type promises to have. The
two most important lines in the project are in
[`crates/core/src/backend.rs`](../crates/core/src/backend.rs):

```rust
pub trait Backend: Send + Sync {
    fn devices(&self) -> Result<Vec<DeviceInfo>>;
    fn open(&self, device: &DeviceInfo, ctx: &RecordContext) -> Result<Box<dyn Source>>;
    // ...
}

pub trait Source: Send {
    fn start_recording(&mut self, path: &Path) -> Result<()>;
    fn stop_recording(&mut self) -> Result<TrackStats>;
    fn level(&self) -> Option<f32> { None }       // a default implementation
    fn health(&self) -> Health { Health::unknown() }
    fn preview(&self) -> Option<Preview> { None }
    // ...
}
```

A **source** is one *open* device. Opening it starts the data flowing (so
the app can show its health light, level meter and preview); recording
just decides whether that data is also written to a file. Dropping the
source closes the device. One source can record many times:

```
Backend::open ──► Source ── start_recording(path) ── stop_recording() ── … ──► drop (closed)
```

- `impl Backend for MacBackend { ... }` makes `MacBackend` fulfil the trait.
- `Box<dyn Source>` means "some value that implements `Source`; I don't
  care which type". This lets the session hold a camera, a microphone and a
  fake device in the same list.
- `Send` / `Sync` are promises that a type is safe to move to / share
  between threads. The compiler checks this, which is why thread bugs are
  rare in Rust.

### Errors: `Result` and `?`

Rust has no exceptions. A function that can fail returns `Result<T, E>`:
either `Ok(value)` or `Err(error)`. The project uses one error type,
[`Error`](../crates/core/src/error.rs), and `Result<T>` is short for
`Result<T, Error>`.

The `?` operator means "if this failed, return the error to my caller now":

```rust
let devices = studio.resolve(&selectors)?;   // stops here on error
let dir = studio.start(&devices, &root)?;
```

`Option<T>` is the same idea for "might be missing": `Some(value)` or `None`.

### Ownership in one paragraph

Every value has one owner. Passing a value moves it (the old variable can't
be used any more). Passing `&value` lends it read-only, and `&mut value`
lends it with permission to change. The compiler makes sure nothing is used
after it's freed, and that nobody reads something while someone else changes
it. When the owner goes out of scope the value is dropped (freed). The
**`Drop`** trait runs code at that moment. Tinybooth uses it so that a session
that's forgotten or interrupted by a crash still finishes its files
(`impl Drop for ActiveSession`).

### Sharing between threads: `Arc`, `Mutex`, atomics, channels

- `Arc<T>`: a shared, reference-counted pointer. `clone()` makes another
  handle to the *same* value. Used for the clock, which every source shares.
- `Mutex<T>`: a lock. `studio.active.lock()` gives exclusive access to the
  running session.
- `AtomicBool` / `AtomicU32`: a single number many threads can read and
  write without a lock. Used for the "stop" flag and the audio level meter.
- `mpsc::channel()`: a queue. One side `send`s, the other `recv`s. Used to
  pass audio buffers to the writer thread and commands to camera threads.
- `std::thread::scope`: start threads that may borrow local data. All of
  them are joined before the block ends. Used to start and stop all
  devices in parallel.

### Closures

`|x| x + 1` is an anonymous function. `move |...| { ... }` takes ownership of
the variables it uses, which is needed when the closure runs on another
thread.

### `cfg`: code for one platform only

```rust
#[cfg(target_os = "macos")]
fn native_backends() -> Vec<Box<dyn Backend>> { ... }
```

Code under `#[cfg(...)]` is only compiled when the condition holds. This is
how the same workspace builds on macOS, Windows and Linux.

### `unsafe` and talking to Apple's frameworks

Rust can call Objective-C/C code, but the compiler can't check that code.
So calls into Apple APIs are wrapped in `unsafe { ... }` blocks. That means
"I, the programmer, checked the rules here". Each block in this project has
a `// SAFETY:` comment saying why it's fine. The `objc2-*` crates provide the
Apple API bindings: `AVCaptureSession::new()` in Rust is
`[[AVCaptureSession alloc] init]` in Objective-C. The `define_class!` macro
creates a small Objective-C class in Rust, which we need for delegate
callbacks (see `FileRecordingDelegate` in
[`camera.rs`](../crates/macos/src/camera.rs)).

### Tests

Tests are ordinary functions marked `#[test]`, usually in a
`mod tests { ... }` at the bottom of the file they test. `assert_eq!(a, b)`
fails the test if `a != b`. `#[ignore]` marks tests that need real hardware;
they only run with `cargo test -- --ignored`.

---

## 3. The crates, one by one

### `crates/core`: the heart (no hardware)

| File | What's in it |
|---|---|
| [`device.rs`](../crates/core/src/device.rs) | `DeviceKind`, `DeviceInfo`, and `assign_indices` (numbers devices `cam0, cam1…` per kind). |
| [`backend.rs`](../crates/core/src/backend.rs) | The `Backend` and `Source` traits, `Permission`, `TrackStats`, and `CompositeBackend`, which merges several backends into one. |
| [`clock.rs`](../crates/core/src/clock.rs) | The `Clock` trait, the real `MonotonicClock`, and `ManualClock` for tests. |
| [`selection.rs`](../crates/core/src/selection.rs) | Parses `cam:0`, `mic:shure`, `screen` into `Selector`s and resolves them to devices. |
| [`naming.rs`](../crates/core/src/naming.rs) | Folder names (`recording_1`), file names (`cam1-logitech-c920.mov`), unique folder creation. |
| [`session.rs`](../crates/core/src/session.rs) | **The most important file.** Opens devices, starts and stops all of them recording together; cleans up on failure; counts dropouts; writes the manifest. |
| [`manifest.rs`](../crates/core/src/manifest.rs) | `session.json`: its fields, reading and writing (atomically). |
| [`studio.rs`](../crates/core/src/studio.rs) | `Studio`: a thread-safe wrapper holding the backend, the switched-on ("armed") devices and at most one running session; checks permissions; reports `Status` (level, health, preview number per device) for the UI. |
| [`health.rs`](../crates/core/src/health.rs) | The green/yellow/red rules (`classify`), the lock-free `HealthMeter` capture code reports to, and `GapDetector`, which spots missing data from timestamps. See [section 6](#6-health-and-previews). |
| [`disk.rs`](../crates/core/src/disk.rs) | How much recording time fits on the disk: `DiskWatch` (the free space, asked for on a background thread), the data rates, and `DiskStatus` (the warning and its words). See [Time left on the disk](#time-left-on-the-disk). |
| [`profile.rs`](../crates/core/src/profile.rs) | `Profile` (inputs to record, a name for each, the output folder), matching saved inputs to connected devices, and `ProfileStore`, which keeps one JSON file per profile. See [Profiles](#profiles) below. |
| [`preview.rs`](../crates/core/src/preview.rs) | `PreviewSlot` (the newest preview image of a camera) and the BGRA→JPEG encoder. |
| [`level.rs`](../crates/core/src/level.rs) | Audio peak / dBFS math, what counts as silent or clipping, and a lock-free `LevelMeter`. |
| [`fake.rs`](../crates/core/src/fake.rs) | `FakeBackend`: pretend devices, failures you can switch on, and an event log for tests. |
| [`error.rs`](../crates/core/src/error.rs) | The single `Error` type. Messages say what went wrong and what to do. |

### `crates/audio`: microphones, on every OS

Uses [`cpal`](https://docs.rs/cpal) (CoreAudio / WASAPI / ALSA) to capture and
[`hound`](https://docs.rs/hound) to write WAV files.

```
sound card ─► cpal callback (real-time thread)        mic thread
              • convert samples to f32                  │
              • update the level meter + health         │  while recording:
              • look for gaps in the capture times      │
              • push the buffer into a channel ────────► WavSink ─► micN.wav
                                                          (+ silence for gaps)
```

The microphone opens when you switch it on, so its meter and health light
work before you record. Recording only tells the mic thread to start (or
stop) writing what arrives. The real-time callback must never wait (on
disk, on a lock), or the audio would crackle. That's why it only hands
buffers to a channel. See
[`lib.rs`](../crates/audio/src/lib.rs) and [`wav.rs`](../crates/audio/src/wav.rs).

### `crates/macos`: cameras and screens on macOS

- [`camera.rs`](../crates/macos/src/camera.rs): one `AVCaptureSession` per
  camera, running from the moment it's switched on, with two outputs. An
  `AVCaptureMovieFileOutput` encodes full-size H.264 in hardware and writes
  `.mov` directly (only while recording). An `AVCaptureVideoDataOutput`
  delivers a tiny 320-pixel copy of every frame for health and previews.
  Rust never touches full-size frames, which is why three cameras cost
  almost no CPU.
- [`phone.rs`](../crates/macos/src/phone.rs): the screen of a plugged-in
  iPhone or iPad, listed as a screen but recorded like a camera.
- [`screen.rs`](../crates/macos/src/screen.rs): ScreenCaptureKit's
  `SCStream` + `SCRecordingOutput`, also writing `.mov` directly. Switching a
  screen on only checks it can be captured; the stream is built when
  recording starts. Displays are listed with CoreGraphics, which needs no
  permission.
- [`window.rs`](../crates/macos/src/window.rs): resizes another application's
  window to the shape chosen for its video, with Apple events
  (what AppleScript sends), which macOS allows one application at a time.
- [`disk.rs`](../crates/macos/src/disk.rs): the free space on a disk, as Finder
  counts it.
- [`permissions.rs`](../crates/macos/src/permissions.rs): asks macOS for
  camera, microphone and screen access.
- [`actor.rs`](../crates/macos/src/actor.rs): the thread-per-device pattern,
  explained in [section 7](#7-threads-who-runs-where).
- [`runloop.rs`](../crates/macos/src/runloop.rs): keeps the CLI's main thread
  servicing macOS events.

### `crates/platform`: choosing backends

`tinybooth_platform::backend()` returns everything this computer can record:
`MacBackend` + `AudioBackend` on macOS, `AudioBackend` elsewhere, or
`FakeBackend` when `TINYBOOTH_FAKE=1` is set. In fake mode `cam2` is shown
as yellow, `mic1` as silent and `mic2` as red, so every health colour can be seen without
hardware.

### `crates/cli`: the `tinybooth` command

- [`lib.rs`](../crates/cli/src/lib.rs): argument definitions (using `clap`'s
  `#[derive(Parser)]`) and the `devices`, `record` and `doctor` commands.
  They take their output stream and stop flag as parameters, so tests can
  run them.
- [`ui.rs`](../crates/cli/src/ui.rs): every piece of text the CLI prints, as
  pure functions. Unit tests check the exact output.
- [`duration.rs`](../crates/cli/src/duration.rs): parses `30s`, `5m`, `1h30m`.
- [`main.rs`](../crates/cli/src/main.rs): wires up Ctrl+C and runs the
  command on a worker thread while the main thread services macOS events.

### `app/`: the desktop app (Tauri)

[Tauri](https://tauri.app) shows a web page (`app/ui/`) in a native window,
using the system's own web view, and lets its JavaScript call Rust functions.

- `ui/intro.js`: the ASCII intro shown while the app loads.
- `ui/qr.js`: the phone remote's QR code, drawn from moving characters.
- `ui/index.html`, `ui/style.css`, `ui/app.js`: the interface. Plain
  HTML/CSS/JS, no framework, no build step.
- `src/main.rs`: registers the commands JavaScript can call
  (`list_devices`, `select_devices`, `start_recording`, `stop_recording`,
  `status`, `preview`, `set_previews`, and the profile commands
  `profiles_state`, `switch_profile`, `create_profile`, `set_input`, …).
  Profile commands share one lock, so edits happen one at a time. Opening
  devices doesn't hold it: that can take seconds, and you can keep changing
  the list meanwhile. It also
  makes sure quitting during a recording finishes the files first.
- `src/commands.rs`: what those commands do, as plain testable functions.
- `src/recorder.rs`: starting and stopping, shared by the window, the phone
  remote and the menu bar, so that only one of them can do it at a time.
- `src/remote.rs`: the phone remote, a small web server (using
  [axum](https://docs.rs/axum)) that only runs while switched on. The top of
  the file lists its requests and explains the secret key. When the phone
  starts or stops, Rust does the work and sends the window a `remote` event,
  which `onRemote` in `app.js` follows.
- `src/menubar.rs`: the menu bar item and the shortcut that works in any
  application. They start and stop the same way as the phone, with the same
  `remote` events. If something goes wrong, they also bring the window forward.
  The shortcut uses Tauri's
  [global-shortcut](https://v2.tauri.app/plugin/global-shortcut/) plugin, which
  registers one key combination with macOS and needs no permission.
- `src/quit.rs`: finishes a running recording before the app ends, whichever
  way it's told to: Command+Q, the Dock, or logging out. Where macOS lets it
  wait (Command+Q, the menu bar, closing the window), it sends the window a
  `quit` event first, and `onQuit` in `app.js` asks "Stop and quit?".
- `remote/`: the page the phone gets. `screenFor` in `remote.js` says what each
  state shows, `draw` puts it on the page.
- `tauri.conf.json`: window size, app name, bundle settings.
- `Info.plist`: the text macOS shows when asking for camera/mic permission.
- `capabilities/default.json`: what the web page is allowed to do (Tauri
  denies everything not listed).
- `ui-dev/mock-tauri.js`: a fake bridge so the UI runs in a normal browser
  (`tools/preview-ui.sh`).

JavaScript calls Rust like this:

```js
const dir = await window.__TAURI__.core.invoke("start_recording", { ids, folder });
```

…which runs this Rust function (slow work is moved off the UI thread):

```rust
#[tauri::command]
async fn start_recording(studio: State<'_, SharedStudio>, ids: Vec<String>, folder: String)
    -> CmdResult<String> { ... }
```

While anything is switched on, the page calls `status` about eight times a
second to update the health lights, level meters and the timer. Each
camera's status includes a `preview_seq` number; only when it changes does
the page fetch the new image with `invoke("preview", { id })`, which returns
a small JPEG as a `data:` URL.

While recording, the page draws a timeline (the "track sheet" part of
`app.js`) from those same previews and levels. It keeps a small picture every
two seconds and a level every quarter second; when a list is full, every other
entry is dropped and new ones are added half as often, so memory stays small
however long the take.

---

### Profiles

A profile ([`profile.rs`](../crates/core/src/profile.rs)) is saved to disk
by Rust, never only in the web page, so the app and the CLI see the same
profiles. The UI never edits a profile itself: it calls a command such as
`set_input`, Rust loads the current profile, changes it, saves it and sends
the new version back, and the page redraws from that (`applyProfile` in
`app.js`).

**Finding devices again.** A profile stores each input's system id *and* its
device name. `Profile::resolve` first matches every input by exact id, then
matches any left over by name (among devices not already claimed). So a
camera plugged into another USB port is still "Guest", and two identical
cameras keep their own names as long as they stay in their ports.

**Names in files.** `Profile::recording_devices` returns the devices to
record with `DeviceInfo::nickname` set to the input's name. The session
names files with `nickname`, falling back to the device name
(`naming::track_file_name`), and writes both names to `session.json`, along
with the input's `description` if it has one.

The fake app (`TINYBOOTH_FAKE=1`) keeps its profiles in a separate
`profiles-fake` folder, and tests use temporary folders
(`TINYBOOTH_CONFIG_DIR`), so neither ever touches your real profiles.

---

## 4. What happens when you press record

Following one click through the code:

0. **Earlier, when you switched devices on** (`app.js` → `syncSelection()`
   → `select_devices` → `Studio::select`): each device was **opened**
   through the backend. On macOS this is where a camera starts, the slowest
   step, so it's already done by the time you press record. Switching a
   device off closes it.
1. **UI** (`app.js` → `start()`): waits for any profile change still being
   saved, then calls `invoke("start_recording")`.
2. **App** (`main.rs`): moves the work to a background thread and calls
   `commands::start_recording`. It loads the current profile and asks it
   for the devices to record (`Profile::recording_devices`, which fails
   clearly if one is unplugged) and its folder.
3. **Studio** (`studio.rs` → `start`): locks its state (so two recordings
   can't start at once), checks OS permissions for every kind being
   recorded, refuses if the disk is full, opens any device that isn't open
   yet (the CLI's case), and hands the open sources to `session::begin`.
4. **Session** (`session.rs` → `begin`):
   1. creates `~/Movies/Tinybooth/<date_time>/` (never reusing a folder);
   2. notes each source's dropout count so far (to count only this take's);
   3. reads the clock once: **time zero**;
   4. **starts recording** every source *in parallel*, so they begin as
      close together as possible;
   5. if anything failed, stops the ones that started, deletes the empty
      folder, and hands the (still open) sources back with the error.
      Nothing half-done is left behind.
5. **Recording.** Each source writes its own file on its own thread. The
   UI keeps polling `status` for the timer, meters and health.
6. **Stop** (`Studio::stop` → `ActiveSession::finish`): stops every source
   recording, in parallel. Each waits until its file is completely written.
   Then it builds and writes `session.json`, including any dropouts. A
   track that failed is marked with an `error`; the other tracks are kept.
   The devices stay open (`into_sources`), ready for the next take.
7. **UI** shows the result (`showResult`): every file with its size and any
   dropouts, to play, show in Finder, or move to the Trash.

The CLI follows the same path from step 3, starting in `cli/src/lib.rs` →
`record`.

---

## 5. Keeping tracks in sync

Separate files are only useful if you can line them up. The approach:

- One **shared clock** (`SharedClock` = `Arc<dyn Clock>`) is handed to every
  source through `RecordContext`.
- The session reads it once just before starting the recordings. This is
  **time zero**.
- Each source reads the same clock **the moment its first media actually
  arrives**:
  - microphones: the first audio buffer after recording starts is stamped
    with its capture time (callback time minus the latency cpal reports),
    accurate to well under a millisecond;
  - cameras: in AVFoundation's "did start recording" callback (accurate to
    about one frame);
  - screens: in ScreenCaptureKit's "did start recording" callback.
- `session.json` stores `start_offset_ms = first_media − time_zero` for each
  track. An editor (or a future auto-sync tool) shifts each track by that
  amount.

**Filling gaps.** A WAV file has no timestamps: each sample simply plays
after the one before it. If a microphone lost half a second and the next
buffer was written straight after the last one, the rest of the track would
play half a second early. So the audio callback sends the length of the gap
along with the buffer that followed it, and the mic thread first writes that
much silence (`Take::write` in [`lib.rs`](../crates/audio/src/lib.rs)).

- A gap before a take's first buffer isn't filled: the start offset already
  covers it.
- A gap is rarely a whole number of samples, so the *total* is rounded, not
  each gap. Otherwise small errors would add up.
- Silence is written in small pieces, so a long gap doesn't need much memory.
- Losses of 4 ms or less can't be told apart from normal timing jitter, so
  they are neither counted nor filled.

**Clock drift.** Over a long recording, separate USB microphones slowly
drift apart because each has its own crystal. Tinybooth records start
offsets but doesn't (yet) resample audio. The guide recommends one audio
interface for long sessions.

---

## 6. Health and previews

### The health light

Every open source owns a `HealthMeter`
([`health.rs`](../crates/core/src/health.rs)). The capture code calls cheap,
lock-free methods on it as data arrives:

| Call | Made by | When |
|---|---|---|
| `frames(n)` | camera frame delegate, audio callback | every frame / audio buffer |
| `add_bytes(n)` / `set_bytes(n)` | audio callback / camera + screen actors | per buffer / every 250 ms (file size) |
| `dropped(gap)` | `GapDetector` | a timestamp jumped further than expected |
| `sound(samples)` | audio callback (microphones only) | every audio buffer |
| `set_backlog(n)` | mic thread | buffers waiting to be written to disk |
| `fail(msg)` | error callbacks, actors | device error, camera stopped, disk error |

`snapshot()` turns those counters into a `Health` (level, frames per second,
bits per second, dropouts, a reason), using the rules in `classify`:

- **red** (`Dropping`): an error, a gap in the last 3 s, or no data for 2 s;
- **yellow** (`Struggling`): disk backlog over 50 buffers, rate below 90 %
  of expected, or a gap in the last 10 s; also a microphone that is silent or
  too loud (see below);
- **green** (`Good`) otherwise; grey (`Unknown`) for the first second, while
  there isn't enough data to measure a rate.

**Finding lost data.** Every frame and audio buffer carries the time it was
captured. `GapDetector` remembers where the last one ended; if the next one
starts noticeably later, data went missing in between (USB bandwidth, an
overloaded system). For audio the tolerance is 4 ms. For video it's 2.5
frames, so a camera that halves its frame rate in dim light shows *yellow*
("running slow") rather than *red*: nothing is lost, it's just slower.

**Silent or too loud.** A muted microphone still sends data on time, so
`sound` also looks at the samples:

- **No sound**: 10 s in which no sample is louder than one step of 16-bit
  sound (1/32768, about -90 dBFS). A muted microphone sends zeros; a working
  one in a quiet room still hisses louder than that. One louder buffer clears it.
- **Too loud**: at least 3 moments at full scale (0.999 or more) in one buffer,
  because clipping flattens whole peaks while a click is one or two samples.
  Held for 5 s.

Each buffer only updates two times in the meter: when the silence began and when
the sound last clipped. That needs no locks, and it doesn't matter who reads the
health or how often. (`LevelMeter` can't be used for this: reading it resets
it, so the app and the phone would take peaks from each other.) The warnings
only show when the light would otherwise be green, so lost data and errors
always come first. `Health.sound` tells the UI that a yellow light is about the
sound: it gets its own explanation, and no "data lost" mark on the track sheet.
A microphone counts as silent only if all its channels are.

When a recording stops, the session subtracts the counts noted at the start,
and writes the dropouts that happened *during the take* into
`session.json` (`dropouts`, `lost_ms`). Microphone gaps are also
[filled with silence](#5-keeping-tracks-in-sync). That silence is not counted
as data that arrived, and the level meter doesn't see it.

### Previews

```
camera ─► AVCaptureSession ─┬─► movie output ─► hardware H.264 ─► cam0.mov   (untouched)
                            └─► data output, scaled to 320 px in hardware
                                  │  (alwaysDiscardsLateVideoFrames = true)
                                  ▼
                       VideoFrameDelegate (macOS dispatch queue)
                         • count the frame, check for gaps    → HealthMeter
                         • every 125 ms (250 ms when recording):
                           BGRA → JPEG (~10 KB)               → PreviewSlot
```

Why this can't hurt the recording: the recording path never passes through
Rust; the preview copy is ~1/36 the size of a 1080p frame and scaled by the
hardware; and with *discard late frames* macOS skips preview frames if the
delegate is ever slow, rather than queueing them. Only the preview misses
frames. (Those skipped frames still count as captured for health, because
they did reach the recording.) Previews can also be switched off entirely
(`Studio::set_previews(false)`); the CLI never makes them.

### Time left on the disk

`Status::disk` says how much recording time still fits ([`disk.rs`](../crates/core/src/disk.rs)).
It's the free space divided by how fast the switched-on inputs fill it:

- **How fast.** A microphone's rate is known exactly (sample rate × channels ×
  32 bits: `Source::fixed_bits_per_second`). Video depends on the picture, so
  before recording `estimate` assumes a lot: 0.2 bits per pixel for cameras
  (12 Mb/s at 1080p30) and 0.1 for screens (25 Mb/s at 4K). While recording,
  `SteadyRate` moves from there to the measured rate over about a minute, as
  video reaches the disk in bursts and the time shown shouldn't jump.
- **How much is free.** `Backend::free_space` asks the operating system. An
  external drive that's asleep can take many seconds to answer, so only
  `DiskWatch`'s own thread ever waits for it. `status` takes the last answer,
  and if that's over 5 s old, starts a thread to get a new one. After 30 s
  without an answer the time left isn't shown.
- **The folder** may not exist yet: then the nearest one above it counts. But a
  missing `/Volumes/My Drive` is a drive that isn't plugged in, so unknown.

Under 30 minutes is `Low` (yellow), under 5 `Critical` (red). Only a disk with
less than 20 MB free stops a recording from starting, and that check waits 2 s at
most. Nothing stops a running one. In tests, `FakeBackend::with_free_space`
pretends how much is free, so no real disk has to be filled.

---

## 7. Threads: who runs where

```
main thread        CLI: services the macOS run loop (permission prompts arrive here)
                   App: Tauri's event loop / UI
worker thread      CLI: runs the command; App: Tauri's blocking pool runs commands
menu bar thread    App: looks up the recording time 5 times a second (`menubar.rs`)
per camera/screen  an "actor" thread owning that device's Apple objects;
                   it also wakes every 250 ms to update health (file size, errors)
per camera         a dispatch queue running the video-frame delegate (health, preview)
per microphone     cpal's real-time callback thread  +  a mic thread (writes WAV)
disk               a short-lived thread asks for the free space every 5 s
macOS queues       delegate callbacks ("did start", "did finish") from AVFoundation
                   and ScreenCaptureKit, which signal the actor through RecState
```

**Why an actor thread per camera?** Apple's capture objects aren't safe to use
from several threads, and Rust marks them as such (they're not `Send`). So
[`actor.rs`](../crates/macos/src/actor.rs) creates each device's objects on a
dedicated thread and keeps them there for their whole life. The rest of the
program sends that thread `Start` / `Stop` messages over a channel and waits
for the reply. To the session it looks like any other `Source`. Health and
previews skip the actor: they live in a `HealthMeter` / `PreviewSlot` that
any thread can read at any time.

**The UI never waits.** `Studio::status`, `Studio::elapsed` and `Studio::preview` use
`try_lock`: if the studio is busy (say, opening a camera, which takes a
second), they answer "busy" immediately instead of freezing the window.

**How delegate callbacks get back to us.** Apple calls our `define_class!`
delegate on its own queue. The delegate records the event in a `RecState`
(a mutex plus a condition variable), and the actor thread, waiting in
`RecState::wait`, wakes up.

---

## 8. Files and crash safety

| Track | Container / codec | Crash behaviour |
|---|---|---|
| Camera | QuickTime `.mov`, H.264 (hardware) | Movie fragments every 2 s: a crash loses at most ~2 s. |
| Screen | QuickTime `.mov`, H.264 (hardware), ≤ 3840×2160, 30 fps | Written by ScreenCaptureKit. |
| Microphone | WAV, 32-bit float, device's native rate/channels | Header rewritten every 2 s (`WavSink::checkpoint`). |
| Manifest | `session.json` | Written to a temp file, then renamed, so it's never half-written. |

Screens larger than 4K (for example a 5K display) are scaled down to fit
3840×2160, because larger H.264 files don't play in many editors and players
(`fit_within` in `screen.rs`).

**Staying awake.** `Studio` holds a `KeepAwake` (from `Backend::keep_awake`)
from just before the devices start recording until the files are finished.
Dropping it lets the computer sleep again. On macOS it's a power assertion
(`awake.rs`), which macOS also drops if the program crashes.

WAV files have a 4 GB limit: about 6 hours for a mono 48 kHz microphone.
A track that reaches the limit, or has a gap too long to fit, stops there
with an error. What was recorded up to then stays playable. RF64 support is
on the roadmap.

---

## 9. How it's tested

| Layer | How | Where |
|---|---|---|
| Core logic | Unit tests with `FakeBackend` and `ManualClock`: exact timings, injected failures (open/start/stop), cleanup, re-recording without reopening, threading | `crates/core/src/*.rs` |
| Health rules | Every traffic-light rule, gap detection, rate/bitrate windows, a drop turning red → yellow → green over time, silent and too loud microphones | `crates/core/src/health.rs`, `crates/macos/src/camera.rs` |
| Time left on the disk | Estimates, wording, thresholds, smoothing, missing folders, unknown free space, a disk that never answers | `crates/core/src/disk.rs`, `crates/core/src/studio.rs` |
| Previews | Valid JPEGs from padded/unpadded buffers, size limits, rate limiting | `crates/core/src/preview.rs`, `crates/macos/src/camera.rs` |
| Audio file writing | Writes real WAV files to temp folders and reads them back, including a simulated crash | `crates/audio/src/wav.rs` |
| Microphone gaps | A pretend microphone that loses data, checking where the silence lands and how long it is | `crates/audio/src/lib.rs` |
| macOS plumbing | Actor message passing, delegate state, 4K scaling, display listing | `crates/macos/src/*.rs` |
| CLI text | Exact expected output for each piece of text | `crates/cli/src/ui.rs` |
| CLI end-to-end | Runs the real `tinybooth` binary with `TINYBOOTH_FAKE=1` | `crates/cli/tests/cli.rs` |
| App commands | Start/stop round trip, selecting devices, previews as `data:` URLs, error messages | `app/src/commands.rs` |
| Menu bar and shortcut | Held keys and double presses, the time, what each state shows, start/stop/failure | `app/src/menubar.rs` |
| Quitting | It asks only while recording; files and `session.json` are finished first, also if asked several times, and a device that hangs can't block it | `app/src/quit.rs` |
| Real hardware | `#[ignore]` tests listing real cameras/mics | `cargo test -- --ignored` |
| UI visuals | Browser preview with a mock bridge | `tools/preview-ui.sh` |

The rule of thumb: **if logic can live in the core, it does**, because there it
can be tested without hardware.

---

## 10. Common changes, step by step

### Adding a CLI option

1. Add a field to `Command::Record` in `crates/cli/src/lib.rs`, with a `///`
   doc comment (clap turns it into `--help` text).
2. Use it in the `record` function.
3. Add a test to the `tests` module at the bottom of the same file.

### Changing the app's look

Edit `app/ui/style.css`. Colours are CSS variables at the top, with a dark
mode block below. Run `tools/preview-ui.sh` and open the printed file to see
changes instantly in a browser, or `TINYBOOTH_FAKE=1 cargo run -p
tinybooth-app` for the real window.

### Adding an app command

1. Write the logic as a plain function in `app/src/commands.rs` and test it.
2. Wrap it in `#[tauri::command]` in `app/src/main.rs` and add it to
   `generate_handler![...]`.
3. Call it from `app/ui/app.js` with `invoke("name", { args })`.

### Adding a new platform

Say, Windows cameras:

1. Create `crates/windows/` (copy `crates/macos/Cargo.toml` as a starting
   point) and put the Windows dependencies under
   `[target.'cfg(target_os = "windows")'.dependencies]`.
2. Implement `Backend` (`devices`, `open`) and `Source` (`start_recording`,
   `stop_recording`, and ideally `health` via a `HealthMeter`).
   The actor pattern from `crates/macos/src/actor.rs` works the same way for
   Media Foundation objects.
3. Read the shared clock (`ctx.clock.now()`) when the first frame arrives and
   return it as `TrackStats::first_media_at`.
4. Add it to `native_backends()` in `crates/platform/src/lib.rs` under
   `#[cfg(target_os = "windows")]`.

The core, CLI and app need no changes. Run the core's tests to check your
understanding of the contract: `session.rs` tests describe exactly how
sources are expected to behave.

---

## 11. Glossary

- **Backend**: code that knows how to list and record one family of devices
  on one platform.
- **Source**: one open device. It can record into a file any number of
  times; dropping it closes the device.
- **Armed**: switched on in the app, so open (live preview and health) but
  not necessarily recording.
- **Health**: green / yellow / red: is the device's data arriving on time? For a
  microphone also: is it silent or too loud?
- **Dropout**: a gap where data from a device went missing.
- **Session**: one press of record: a folder, several tracks, a manifest.
- **Track**: one device's file within a session.
- **Manifest**: `session.json`, describing the session's tracks and offsets.
- **Profile**: a saved setup: which inputs are on, a name for each, and
  where recordings go.
- **Nickname**: an input's name from the profile ("Host"), used in file
  names instead of the device name.
- **Studio**: the object the CLI and app talk to; owns the backend, the
  switched-on devices and the current session.
- **Selector**: a parsed source choice like `cam:0` or `mic:shure`.
- **Actor**: a thread that owns some objects exclusively and is controlled
  by messages.
- **Delegate**: an object Apple's frameworks call back when something
  happens (e.g. "file finished").
- **dBFS**: decibels relative to full scale; 0 dBFS is the loudest a digital
  signal can be.
- **Movie fragment**: a self-contained chunk of a `.mov`; makes files
  recoverable after a crash.
- **crate / workspace / trait / `Result` / `Arc` / `cfg`**: see
  [section 2](#2-rust-in-fifteen-minutes).
