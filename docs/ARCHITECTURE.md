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
6. [Threads: who runs where](#6-threads-who-runs-where)
7. [Files and crash safety](#7-files-and-crash-safety)
8. [How it's tested](#8-how-its-tested)
9. [Common changes, step by step](#9-common-changes-step-by-step)
10. [Glossary](#10-glossary)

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
              │ defines the Backend + Recorder traits ("plugs")   │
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
  permissions, runs in CI. Almost all the logic (naming, folders, starting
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
    fn open(&self, device: &DeviceInfo, path: &Path, ctx: &RecordContext)
        -> Result<Box<dyn Recorder>>;
    // ...
}

pub trait Recorder: Send {
    fn start(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<TrackStats>;
    fn level(&self) -> Option<f32> { None }   // a default implementation
}
```

- `impl Backend for MacBackend { ... }` makes `MacBackend` fulfil the trait.
- `Box<dyn Recorder>` means "some value that implements `Recorder`; I don't
  care which type". This lets the session hold a camera recorder, a
  microphone recorder and a fake recorder in the same list.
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
  handle to the *same* value. Used for the clock, which every recorder shares.
- `Mutex<T>`: a lock. `studio.active.lock()` gives exclusive access to the
  running session.
- `AtomicBool` / `AtomicU32`: a single number many threads can read and
  write without a lock. Used for the "stop" flag and the audio level meter.
- `mpsc::channel()`: a queue. One side `send`s, the other `recv`s. Used to
  pass audio buffers to the writer thread and commands to camera threads.
- `std::thread::scope`: start threads that may borrow local data. All of
  them are joined before the block ends. Used to start and stop all
  recorders in parallel.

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
| [`backend.rs`](../crates/core/src/backend.rs) | The `Backend` and `Recorder` traits, `Permission`, `TrackStats`, and `CompositeBackend`, which merges several backends into one. |
| [`clock.rs`](../crates/core/src/clock.rs) | The `Clock` trait, the real `MonotonicClock`, and `ManualClock` for tests. |
| [`selection.rs`](../crates/core/src/selection.rs) | Parses `cam:0`, `mic:shure`, `screen` into `Selector`s and resolves them to devices. |
| [`naming.rs`](../crates/core/src/naming.rs) | Folder names (`2026-12-28_14-30-05`), file names (`cam1-logitech-c920.mov`), unique folder creation. |
| [`session.rs`](../crates/core/src/session.rs) | **The most important file.** Opens, starts and stops all recorders together; cleans up on failure; writes the manifest. |
| [`manifest.rs`](../crates/core/src/manifest.rs) | `session.json`: its fields, reading and writing (atomically). |
| [`studio.rs`](../crates/core/src/studio.rs) | `Studio`: a thread-safe wrapper holding the backend and at most one running session; checks permissions; reports `Status` for the UI. |
| [`level.rs`](../crates/core/src/level.rs) | Audio peak / dBFS math and a lock-free `LevelMeter`. |
| [`fake.rs`](../crates/core/src/fake.rs) | `FakeBackend`: pretend devices, failures you can switch on, and an event log for tests. |
| [`error.rs`](../crates/core/src/error.rs) | The single `Error` type. Messages say what went wrong and what to do. |

### `crates/audio`: microphones, on every OS

Uses [`cpal`](https://docs.rs/cpal) (CoreAudio / WASAPI / ALSA) to capture and
[`hound`](https://docs.rs/hound) to write WAV files.

```
sound card ─► cpal callback (real-time thread)        writer thread
              • convert samples to f32                  │
              • update the level meter                  │
              • note the time of the first buffer       │
              • push the buffer into a channel ────────► WavSink ─► micN.wav
```

The real-time callback must never wait (on disk, on a lock), or the audio
would crackle. That's why it only hands buffers to a channel. See
[`lib.rs`](../crates/audio/src/lib.rs) and [`wav.rs`](../crates/audio/src/wav.rs).

### `crates/macos`: cameras and screens on macOS

- [`camera.rs`](../crates/macos/src/camera.rs): one `AVCaptureSession` per
  camera, with an `AVCaptureMovieFileOutput` that encodes H.264 in hardware
  and writes `.mov` directly. Rust never touches individual frames, which is
  why three cameras cost almost no CPU.
- [`screen.rs`](../crates/macos/src/screen.rs): ScreenCaptureKit's
  `SCStream` + `SCRecordingOutput`, also writing `.mov` directly. Displays are
  listed with CoreGraphics, which needs no permission.
- [`permissions.rs`](../crates/macos/src/permissions.rs): asks macOS for
  camera, microphone and screen access.
- [`actor.rs`](../crates/macos/src/actor.rs): the thread-per-recorder pattern,
  explained in [section 6](#6-threads-who-runs-where).
- [`runloop.rs`](../crates/macos/src/runloop.rs): keeps the CLI's main thread
  servicing macOS events.

### `crates/platform`: choosing backends

`tinybooth_platform::backend()` returns everything this computer can record:
`MacBackend` + `AudioBackend` on macOS, `AudioBackend` elsewhere, or
`FakeBackend` when `TINYBOOTH_FAKE=1` is set.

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

- `ui/index.html`, `ui/style.css`, `ui/app.js`: the interface. Plain
  HTML/CSS/JS, no framework, no build step.
- `src/main.rs`: registers the commands JavaScript can call
  (`list_devices`, `start_recording`, `stop_recording`, `status`, …). It also
  makes sure quitting during a recording finishes the files first.
- `src/commands.rs`: what those commands do, as plain testable functions.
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

While recording, the page calls `status` ten times a second to update the
timer and the level meters.

---

## 4. What happens when you press record

Following one click through the code:

1. **UI** (`app.js` → `start()`): collects the ids of the switched-on
   devices and calls `invoke("start_recording", { ids, folder })`.
2. **App** (`main.rs`): moves the work to a background thread and calls
   `commands::start_recording`, which looks the ids up with
   `Studio::resolve_ids`.
3. **Studio** (`studio.rs` → `start`): locks the session slot (so two
   recordings can't start at once), checks OS permissions for every kind
   being recorded, and calls `session::start`.
4. **Session** (`session.rs` → `start` / `open_and_start`):
   1. creates `~/Movies/Tinybooth/<date_time>/` (never reusing a folder);
   2. **opens** every recorder through the backend. On macOS this is where a
      camera is opened, the slowest step;
   3. reads the clock once: **time zero**;
   4. **starts** every recorder *in parallel*, so they begin as close
      together as possible;
   5. if anything failed, stops the ones that started, deletes the empty
      folder, and returns the error. Nothing half-done is left behind.
5. **Recording.** Each recorder writes its own file on its own thread. The
   UI polls `status` for the timer and meters.
6. **Stop** (`ActiveSession::stop`): stops every recorder in parallel. Each
   waits until its file is completely written. Then it builds and writes
   `session.json`. A track that failed is marked with an `error` in the
   manifest; the other tracks are kept.
7. **UI** shows the list of saved files and a **Show in Finder** button.

The CLI follows the same path from step 3, starting in `cli/src/lib.rs` →
`record`.

---

## 5. Keeping tracks in sync

Separate files are only useful if you can line them up. The approach:

- One **shared clock** (`SharedClock` = `Arc<dyn Clock>`) is handed to every
  recorder through `RecordContext`.
- The session reads it once just before starting the recorders. This is
  **time zero**.
- Each recorder reads the same clock **the moment its first media actually
  arrives**:
  - microphones: in the first audio callback, minus the capture latency cpal
    reports (accurate to well under a millisecond);
  - cameras: in AVFoundation's "did start recording" callback (accurate to
    about one frame);
  - screens: in ScreenCaptureKit's "did start recording" callback.
- `session.json` stores `start_offset_ms = first_media − time_zero` for each
  track. An editor (or a future auto-sync tool) shifts each track by that
  amount.

**Clock drift.** Over a long recording, separate USB microphones slowly
drift apart because each has its own crystal. Tinybooth records start
offsets but doesn't (yet) resample audio. The README recommends one audio
interface for long sessions.

---

## 6. Threads: who runs where

```
main thread        CLI: services the macOS run loop (permission prompts arrive here)
                   App: Tauri's event loop / UI
worker thread      CLI: runs the command; App: Tauri's blocking pool runs commands
per camera/screen  an "actor" thread owning that device's Apple objects
per microphone     cpal's real-time callback thread  +  a WAV writer thread
macOS queues       delegate callbacks ("did start", "did finish") from AVFoundation
                   and ScreenCaptureKit, which signal the actor through RecState
```

**Why an actor thread per camera?** Apple's capture objects aren't safe to use
from several threads, and Rust marks them as such (they're not `Send`). So
[`actor.rs`](../crates/macos/src/actor.rs) creates each recorder's objects on a
dedicated thread and keeps them there for their whole life. The rest of the
program sends that thread `Start` / `Stop` messages over a channel and waits
for the reply. To the session it looks like any other `Recorder`.

**How delegate callbacks get back to us.** Apple calls our `define_class!`
delegate on its own queue. The delegate records the event in a `RecState`
(a mutex plus a condition variable), and the actor thread, waiting in
`RecState::wait`, wakes up.

---

## 7. Files and crash safety

| Track | Container / codec | Crash behaviour |
|---|---|---|
| Camera | QuickTime `.mov`, H.264 (hardware) | Movie fragments every 2 s: a crash loses at most ~2 s. |
| Screen | QuickTime `.mov`, H.264 (hardware), ≤ 3840×2160, 30 fps | Written by ScreenCaptureKit. |
| Microphone | WAV, 32-bit float, device's native rate/channels | Header rewritten every 2 s (`WavSink::checkpoint`). |
| Manifest | `session.json` | Written to a temp file, then renamed, so it's never half-written. |

Screens larger than 4K (for example a 5K display) are scaled down to fit
3840×2160, because larger H.264 files don't play in many editors and players
(`fit_within` in `screen.rs`).

WAV files have a 4 GB limit: about 6 hours for a mono 48 kHz microphone.
RF64 support is on the roadmap.

---

## 8. How it's tested

| Layer | How | Where |
|---|---|---|
| Core logic | Unit tests with `FakeBackend` and `ManualClock`: exact timings, injected failures (open/start/stop), cleanup, threading | `crates/core/src/*.rs` |
| Audio file writing | Writes real WAV files to temp folders and reads them back, including a simulated crash | `crates/audio/src/wav.rs` |
| macOS plumbing | Actor message passing, delegate state, 4K scaling, display listing | `crates/macos/src/*.rs` |
| CLI text | Exact expected output for each piece of text | `crates/cli/src/ui.rs` |
| CLI end-to-end | Runs the real `tinybooth` binary with `TINYBOOTH_FAKE=1` | `crates/cli/tests/cli.rs` |
| App commands | Start/stop round trip, error messages | `app/src/commands.rs` |
| Real hardware | `#[ignore]` tests listing real cameras/mics | `cargo test -- --ignored` |
| UI visuals | Browser preview with a mock bridge | `tools/preview-ui.sh` |

The rule of thumb: **if logic can live in the core, it does**, because there it
can be tested without hardware.

---

## 9. Common changes, step by step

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
2. Implement `Backend` (`devices`, `open`) and `Recorder` (`start`, `stop`).
   The actor pattern from `crates/macos/src/actor.rs` works the same way for
   Media Foundation objects.
3. Read the shared clock (`ctx.clock.now()`) when the first frame arrives and
   return it as `TrackStats::first_media_at`.
4. Add it to `native_backends()` in `crates/platform/src/lib.rs` under
   `#[cfg(target_os = "windows")]`.

The core, CLI and app need no changes. Run the core's tests to check your
understanding of the contract: `session.rs` tests describe exactly how
recorders are expected to behave.

---

## 10. Glossary

- **Backend**: code that knows how to list and record one family of devices
  on one platform.
- **Recorder**: one running capture of one device into one file.
- **Session**: one press of record: a folder, several tracks, a manifest.
- **Track**: one device's file within a session.
- **Manifest**: `session.json`, describing the session's tracks and offsets.
- **Studio**: the object the CLI and app talk to; owns the backend and the
  current session.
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
