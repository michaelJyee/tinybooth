<p align="center">
  <img src="app/icons/128x128@2x.png" width="96" alt="">
</p>

<h1 align="center">Tinybooth</h1>

<p align="center">
  Record several cameras, microphones and screens at once.<br>
  <b>Each one goes to its own file</b>, ready to edit.
</p>

---

Tinybooth is a free, open-source recorder for the simplest jobs people use OBS
for: a podcast with three cameras and three mics, a screen recording with
your face and voice, an interview. There are no scenes or layouts to set up.
You pick your sources, press record, and get clean separate files.

```
~/Movies/Tinybooth/2026-12-28_14-30-05/
  cam0-insta360-link-2.mov           ← 1080p H.264, hardware encoded
  cam1-facetime-hd-camera.mov
  cam2-iphone-camera.mov
  mic0-shure-mv7.wav                 ← uncompressed 32-bit float
  mic1-macbook-pro-microphone.wav
  mic2-usb-microphone.wav
  screen0-external-display-1.mov     ← up to 4K @ 30 fps
  session.json                       ← when each track started, to line them up
```

## Features

- **Separate files for every source.** Re-edit, re-sync or replace one
  camera or voice without touching the others.
- **One shared clock.** Every track's start time is measured against the same
  clock and written to `session.json`, so tracks line up in your editor.
- **Light on your computer.** Video is encoded by the Mac's hardware encoder.
  Three 1080p cameras use almost no CPU.
- **Crash-tolerant.** Video files are written in 2-second fragments and the
  WAV header is updated every 2 seconds, so a crash or power cut loses
  seconds, not the session.
- **Desktop app and command line.** A small, simple window, plus a
  `tinybooth` command for scripts and terminal users.
- **Checks permissions first.** If macOS blocks the camera, microphone or
  screen, Tinybooth tells you exactly which setting to change.

## Platform support

|                       | macOS 14+ | Windows | Linux   |
|-----------------------|:---------:|:-------:|:-------:|
| Microphones           | ✅        | ✅      | ✅      |
| Cameras               | ✅        | planned | planned |
| Screens               | ✅ (15+)  | planned | planned |
| Desktop app           | ✅        | planned | planned |

Microphone capture is cross-platform already. Cameras and screens need one
backend per OS; see [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md#adding-a-new-platform)
for how to add one.

## Getting started

You need [Rust](https://rustup.rs) (1.85 or newer) and, on macOS, Xcode's
command-line tools (`xcode-select --install`).

```sh
git clone <this repository> tinybooth
cd tinybooth

# The desktop app
cargo run -p tinybooth-app

# The command-line tool
cargo run -p tinybooth-cli -- devices
```

To install the `tinybooth` command on your PATH:

```sh
cargo install --path crates/cli
```

To build a double-clickable `Tinybooth.app` and `.dmg`, run `make bundle`.
Run `make install-app` to also copy it into `/Applications`.

## Using the app

1. Switch on the cameras, microphones and screens you want.
2. Press the red button (or the space bar).
3. Press it again to stop. Tinybooth finishes the files and shows you where
   they are.

Click **Saves to …** to choose a different folder. Your choices are
remembered next time.

## Using the command line

```sh
$ tinybooth devices
Cameras
  cam0    Insta360 Link 2              1920x1080
  cam1    FaceTime HD Camera           1920x1080
  cam2    iPhone Camera                1920x1080

Microphones
  mic0    Shure MV7+                   48 kHz · 1 ch
  mic1    MacBook Pro Microphone       48 kHz · 1 ch
  mic2    USB Microphone               48 kHz · 1 ch

Screens
  screen0 External Display 1           5120x2880
```

```sh
# Three cameras and three microphones
tinybooth record cam:0 cam:1 cam:2 mic:0 mic:1 mic:2

# Every camera and every mic, into a specific folder
tinybooth record cam mic -o ~/Desktop/podcast

# Screen + one mic, stop automatically after 10 minutes
tinybooth record screen mic:shure --duration 10m

# Check permissions and devices
tinybooth doctor
```

While recording you see a timer and a level meter for each microphone. Press
**Ctrl+C** to stop. Tinybooth then finishes every file and prints a summary:

```
■ Stopped after 00:42:17
  ✓ cam0-insta360-link-2.mov     1920x1080 · H.264        starts +412 ms
  ✓ mic0-shure-mv7.wav           48 kHz · 1 ch · 2537.1 s starts +21 ms
  …
Saved to ~/Movies/Tinybooth/2026-12-28_14-30-05
```

Sources can be written as `cam:0` or `cam0`, `cam` / `cam:all` for every
camera, or part of the device's name: `mic:shure`. Run `tinybooth record
--help` for all options.

## Lining tracks up in an editor

Every track starts recording at almost the same moment, usually within a few
hundred milliseconds. `session.json` records the exact offsets:

```json
{
  "started_at": "2026-12-28T14:30:05.123-05:00",
  "duration_ms": 2537114.2,
  "tracks": [
    { "label": "cam0", "file": "cam0-insta360-link-2.mov", "start_offset_ms": 412.7, ... },
    { "label": "mic0", "file": "mic0-shure-mv7.wav",       "start_offset_ms": 20.5,  ... }
  ]
}
```

To sync, place each clip on the timeline `start_offset_ms` after zero. For a
quick manual check, clap once at the start of a recording. The clap is easy
to line up visually in any editor.

## Hardware tips for multi-camera setups

- **USB bandwidth is the usual limit, not the computer.** Most webcams are
  USB 2.0. Plug cameras into different ports rather than one cheap hub.
  If a camera fails to start, try a different port first.
- **Separate USB microphones drift.** Each has its own internal clock, and
  over an hour their tracks can drift apart by a second or more. For long
  recordings, use one audio interface with several inputs. Its inputs share
  one clock and still show up as separate channels.
- **Disk space.** Plan for roughly 2–5 GB per camera per hour, and about
  700 MB per microphone per hour.

## Permissions (macOS)

The first time you record a camera, microphone or screen, macOS asks for
permission. The permission belongs to the app you run Tinybooth from: the
Tinybooth app itself, or your terminal (Terminal, iTerm, VS Code…) for the
CLI. If you said no by mistake, open **System Settings → Privacy & Security**,
allow the app under **Camera**, **Microphone** or **Screen & System Audio
Recording**, and restart it. `tinybooth doctor` shows the current state.

## Development

Common tasks have `make` shortcuts. Run `make` on its own to list them all:

```sh
make app-fake     # run the app with pretend devices
make test         # every test, no hardware needed (≈110 tests)
make test-hw      # the tests that talk to real cameras and mics
make check        # what CI runs: format check, lint, all tests
make bundle       # build Tinybooth.app and a .dmg
make install-app  # …and copy Tinybooth.app into /Applications
```

The plain `cargo` equivalents are `cargo test --workspace`, `cargo clippy
--workspace --all-targets` and `cargo fmt`.

- **Fake devices.** `TINYBOOTH_FAKE=1 cargo run -p tinybooth-app` (or
  `-p tinybooth-cli`) uses pretend cameras and microphones. You can try
  everything without permissions or hardware.
- **UI without Rust.** `tools/preview-ui.sh` builds a browser-only preview of
  the app's interface with fake devices. Open the printed file in any browser.
- **New to Rust?** [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) explains
  how the project fits together and the Rust you need to read it.

```
crates/
  core/       platform-independent logic: sessions, clock, files, manifest
  audio/      microphones on every OS (cpal → WAV)
  macos/      cameras and screens on macOS (AVFoundation, ScreenCaptureKit)
  platform/   picks the right backends for the current OS
  cli/        the `tinybooth` command
app/          the desktop app (Tauri: Rust + a small HTML/CSS/JS UI)
docs/         ARCHITECTURE.md
```

## Roadmap

- Windows backend (Media Foundation cameras, Windows.Graphics.Capture screens)
- Linux backend (V4L2 cameras, PipeWire screens)
- Live camera previews in the app
- Choose resolution / frame rate per camera
- Optional system-audio track
- RF64 audio files for recordings longer than ~6 hours per mic

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at
your option. Contributions are accepted under the same terms.
