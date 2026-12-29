<p align="center">
  <img src="app/icons/icon-animated.svg" width="96" alt="">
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
~/Movies/Podcast/2026-12-28_14-30-05/
  cam0-host.mov                      ← 1080p H.264, hardware encoded
  cam1-guest.mov                       (named after your inputs: "Host", "Guest", …)
  cam2-wide.mov
  mic0-host.wav                      ← uncompressed 32-bit float
  mic1-guest.wav
  mic2-room.wav
  screen0-slides.mov                 ← up to 4K @ 30 fps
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
- **Displays, apps or single windows.** Record a whole screen, everything
  one application shows, or one window, each to its own file.
- **Profiles.** Save setups like "Podcast" or "Screen tutorial": which
  inputs are on, a name for each ("Host", "Guest"), and where recordings go.
  Switch between them in one click. File names use your input names.
- **Desktop app and command line.** A small, simple window, plus a
  `tinybooth` command for scripts and terminal users.
- **Live health light for every input.** Green: all data is arriving.
  Yellow: it's struggling (running slow, or the disk is falling behind).
  Red: data was lost. Next to it you see what's coming in: frames per second
  and megabits per second.
- **Small camera previews.** Each switched-on camera shows a 200-pixel live
  picture, so you know it's pointed the right way. Previews never slow the
  recording down (see [below](#previews-and-performance)).
- **Light and dark.** Follows your Mac's setting until you pick one with the
  switch at the top right.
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

### Install with one line

You need a Mac with Apple Silicon (M1 or later) and macOS 14 or later. Paste
this into **Terminal**:

```sh
curl -fsSL https://raw.githubusercontent.com/michaelJyee/tinybooth/master/install.sh | bash
```

It downloads the latest release, checks it and puts **Tinybooth** in your
Applications folder ([read the script](install.sh)). Run it again to update.
To uninstall, move Tinybooth to the Trash.

### Install with Homebrew

Prefer Homebrew? In one line:

```sh
brew tap michaeljyee/tinybooth https://github.com/michaelJyee/tinybooth && brew install --cask michaeljyee/tinybooth/tinybooth
```

Or step by step:

1. **Get Homebrew**, if you don't have it: follow the one-line install on
   [brew.sh](https://brew.sh). To check, open **Terminal** and run
   `brew --version`.
2. **Add the Tinybooth tap.** A tap is a place Homebrew looks for apps; this
   repository is one. You only do this once:

   ```sh
   brew tap michaeljyee/tinybooth https://github.com/michaelJyee/tinybooth
   ```

3. **Install the app:**

   ```sh
   brew install --cask michaeljyee/tinybooth/tinybooth
   ```

4. **Open Tinybooth** from your Applications folder, or run
   `open -a Tinybooth`. macOS asks for the camera, microphone and screen the
   first time you use each one (see [Permissions](#permissions-macos)).

| To…                                       | Run                                                    |
|-------------------------------------------|--------------------------------------------------------|
| Update to the latest version              | `brew update && brew upgrade --cask michaeljyee/tinybooth/tinybooth` |
| Uninstall                                 | `brew uninstall --cask michaeljyee/tinybooth/tinybooth` |
| Uninstall and delete profiles and settings | `brew uninstall --zap --cask michaeljyee/tinybooth/tinybooth` |
| Remove the tap (after uninstalling)       | `brew untap michaeljyee/tinybooth`                     |

Quit Tinybooth before updating. None of these touch your recordings.

- **"It seems there is already an App at '/Applications/Tinybooth.app'"**: you
  installed Tinybooth by hand earlier. Move that copy to the Trash and install
  again. Your profiles are kept.
- **Not notarized yet.** Apple hasn't checked the app, so macOS would normally
  block it the first time. The Homebrew install clears that block for you.
- Homebrew installs the desktop app only. For the `tinybooth` command, see
  [Build it yourself](#build-it-yourself).

### Download it by hand

Download the latest zip from the
[Releases](https://github.com/michaelJyee/tinybooth/releases) page, unzip it
and drag **Tinybooth** into Applications. The release notes explain the
one-time "Open Anyway" step.

### Build it yourself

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

1. Click **Add Camera**, **Add Microphone** or **Add Screen** (on
   the right of each section) and pick the inputs you want. Only the inputs
   you add are listed. Each one opens right away:
   cameras and screens show a small preview, microphones a level meter, and
   everything gets a health light (see below). **Add Screen** opens a window
   where you can pick whole displays or open applications: all of an app's
   windows, or just one of them (if that window is resized while recording,
   the video scales it to fit).
2. Press the red button (or the space bar).
3. Press it again to stop. Tinybooth finishes the files and shows you where
   they are.

Only one Tinybooth runs at a time, since two would fight over the same
cameras and microphones. Opening it again just brings the open window to the
front.

Each input has a switch, so you can leave one out of a take without losing
its name or settings. Only the switch turns it on or off; clicking elsewhere
on its row does nothing. To take an input out of the list, hover over it and
click **×**.

**Resolution and frame rate.** A switched-on camera has two small pickers:
the resolution (with its shape, such as 16:9, 4:3 or 9:16 for portrait) and
the frame rate, listing only what that camera offers. **Auto resolution**
records 1080p if the camera can, otherwise its best. The choice is saved in
the profile; a profile used with a camera that doesn't offer the saved mode
falls back to Auto.

**Camera audio.** Many webcams (and an iPhone used as a camera) have their
own microphone. For those, a switched-on camera shows **Record audio from
this camera**: tick it to record that microphone's sound into the camera's
video file. It's off by default, as you usually record a better microphone
separately. A camera with no microphone of its own doesn't show the box. A
maker's virtual camera (such as **Insta360 Virtual Camera**, made by the
Insta360 Link Controller app) uses that maker's microphone, if exactly one is
plugged in.

### Profiles

Everything you set up belongs to the current **profile**, shown at the top
left ("Default" to begin with). Click its name to switch profiles or to
create, duplicate, rename or delete one. Each profile remembers:

- **which inputs you added, and which are switched on**;
- **each camera's resolution and frame rate, and whether it records its own
  audio**;
- **a name for each input.** Hover over an input and click ✎ to name it,
  e.g. "Host". The name is used in the file name (`cam0-host.mov`) and in
  `session.json`. Leave it blank to go back to the device's own name;
- **where recordings go.** Click **saves to …** to change the folder.

Changes are saved automatically. If an input in the profile isn't plugged
in, it's shown as *Not connected*. Recording waits until you plug it in or
switch it off, so a camera can't go missing from a recording unnoticed.
Plugging a camera into a different USB port is fine: Tinybooth finds it by
name. **Remove** takes an unplugged input out of the profile.

Profiles are small JSON files in
`~/Library/Application Support/Tinybooth/profiles/`, shared with the
command line. You can back them up or copy them to another Mac.

### The health light

| Light | Means | What to do |
|-------|-------|------------|
| 🟢 green | Everything the device sends is arriving on time. | Nothing. |
| 🟡 yellow | Struggling: fewer frames than expected (often a camera lowering its frame rate in dim light), the disk falling behind, or a drop in the last 10 seconds. | Add light, use a faster disk, or move the camera to another USB port. |
| 🔴 red | Data was lost in the last 3 seconds, the device stopped sending, or it reported an error. | Check the cable and USB hub; see [hardware tips](#hardware-tips-for-multi-camera-setups). |

The text next to the light shows what's being captured, for example
`30 fps · 8.1 Mb/s` for a recording camera or `48.0 kHz · 1.5 Mb/s` for a
microphone. Every dropout during a recording is also counted in the result
card and in `session.json` (`dropouts`, `lost_ms`).

While recording, each input also gets a thin line graph of its data rate over
the last minute, in the same colors as the light. A dip that turned yellow or
red stays visible after the light goes back to green, so you can see a hiccup
you missed.

### Previews and performance

Previews are cheap by design. The full-size video goes straight from the
camera to the Mac's hardware encoder and onto disk; Tinybooth never touches
it. For the preview, macOS makes a separate 320-pixel copy of each frame
(about 1/36 of a 1080p frame), and Tinybooth turns 8 of those per second
into a small JPEG (4 per second while recording). If anything about the
preview falls behind, macOS throws away *preview* frames only. The recording
never waits. To be extra careful on a slow Mac, click **Hide previews**.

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
  screen1 Keynote                      1 window
  screen2 Keynote — Episode slides     1440×900
```

Open applications (and their windows) are listed once Tinybooth has the
Screen Recording permission.

```sh
# Three cameras and three microphones
tinybooth record cam:0 cam:1 cam:2 mic:0 mic:1 mic:2

# Every camera and every mic, into a specific folder
tinybooth record cam mic -o ~/Desktop/podcast

# Screen + one mic, stop automatically after 10 minutes
tinybooth record screen mic:shure --duration 10m

# Record a profile set up in the app (its inputs, names and folder)
tinybooth record --profile Podcast

# Only some of a profile's inputs, still with the profile's names
tinybooth record --profile Podcast cam:0 mic:0

# List profiles and whether their inputs are connected
tinybooth profiles

# Check permissions and devices
tinybooth doctor
```

While recording you see a timer, a health dot for each source and a level
meter for each microphone. Press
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
    { "label": "mic0", "file": "mic0-shure-mv7.wav",       "start_offset_ms": 20.5,  ... },
    { "label": "cam1", "file": "cam1-usb-camera.mov",      "start_offset_ms": 398.1,
      "dropouts": 2, "lost_ms": 133.4, ... }
  ]
}
```

`dropouts` and `lost_ms` only appear for tracks that lost data.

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
CLI. In the app, an input Tinybooth isn't allowed to use says **No
permission** with an **Allow access…** button: it asks macOS, or, if you
already said no, opens the right page of System Settings. You can also go
there yourself: open **System Settings → Privacy & Security**,
allow the app under **Camera**, **Microphone** or **Screen & System Audio
Recording**, and restart it. `tinybooth doctor` shows the current state.

**Allowed, but it still won't record?** macOS may be holding on to the
permission of an older Tinybooth build. Quit Tinybooth, run
`make reset-permissions` (or `tccutil reset All org.tinybooth.desktop`),
open it again and allow access when asked. For the screen, macOS then wants
Tinybooth restarted once more. Apps built with `make bundle` keep their
permissions across rebuilds.

## Development

Common tasks have `make` shortcuts. Run `make` on its own to list them all:

```sh
make app-fake     # run the app with pretend devices
make test         # every test, no hardware needed (≈110 tests)
make test-hw      # the tests that talk to real cameras and mics
make check        # format check, lint and all tests (run before pushing)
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

### Making a release

1. Set the new version in `app/tauri.conf.json` and `Cargo.toml`, and commit.
2. Tag it and push the tag: `git tag v0.2.0 && git push origin v0.2.0`.

The **Release** GitHub Action builds the app on a Mac, zips it
(`make zip` does the same locally) and publishes the release with the zip
attached. To try the build without releasing, run the workflow by hand from
the Actions tab: the zip is attached to the run instead.

It then updates the Homebrew cask, [`Casks/tinybooth.rb`](Casks/tinybooth.rb)
(written by `tools/homebrew-cask.sh`), and commits it to `master`: this
repository is also the Homebrew tap.

## Roadmap

- Windows backend (Media Foundation cameras, Windows.Graphics.Capture screens)
- Linux backend (V4L2 cameras, PipeWire screens)
- Choose resolution / frame rate per camera
- Optional system-audio track
- RF64 audio files for recordings longer than ~6 hours per mic

## License

Licensed under the [Apache License 2.0](LICENSE). Contributions are accepted
under the same license.
