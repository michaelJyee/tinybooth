# Tinybooth guide

The details behind the [README](../README.md): installing with Homebrew,
using the app and the command line, syncing tracks, and hardware tips.

## Install with Homebrew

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
  [Build it yourself](../README.md#build-it-yourself).

## Using the app

A short intro plays while the app loads; click or press any key to skip it.
With **Reduce motion** on (System Settings → Accessibility), it's a still picture.

1. Click **Add Camera**, **Add Microphone** or **Add Screen** (on
   the right of each section) and pick the inputs you want. Only the inputs
   you add are listed. Each one opens right away:
   cameras and screens show a small preview, microphones a level meter, and
   everything gets a health light (see below). **Add Screen** opens a window
   where you can pick whole displays or open applications: an app's
   front window (the video switches when you bring another of its windows to
   the front), or always the same one. Only the window is recorded, even if
   you move it or something covers it. The video keeps the size it started
   with, so a window of another size is scaled to fit.
2. Press the red button (or the space bar).
3. Press it again to stop. Tinybooth finishes the files and shows the result:
   every file with a picture or its sound, its size, and whether any data was
   lost. Click a file to play it, open the folder, or delete the take (it goes
   to the Trash).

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

**Video size.** A switched-on application or window has a size picker:
1920×1080 or 1280×720 (16:9), 1080×1920 (9:16, for Shorts and Reels),
1080×1080 (square) or 1440×1080 (4:3). Tinybooth resizes the real window to
that shape and records at exactly that size. **Window's own size** leaves the
window alone. Good to know:

- macOS asks once per application: "Tinybooth wants to control Safari".
  Tinybooth only sends it the new size. If you said no, **Allow access…** on
  the input opens the page of System Settings where you can change that. No
  restart needed. Without it, the video still has the size you picked, with
  black bars around the window.
- Some applications, such as Zoom and Slack, can't be resized by others. Their
  size picker is greyed out and shows what the video will measure in pixels.
  Resize the window yourself before you record to change that.
- A window too big for your screen gets the largest size of that shape that
  fits, and the video is scaled.
- Some windows have a smallest or fixed size, and one in full screen can't be
  resized. The input then says the video gets bars.
- You can still resize the window yourself. If it has another shape when you
  start recording, it's put right first.

**Screen audio.** A switched-on screen or application shows a similar box:
**Record audio from Safari** (or whichever application) records that
application's sound into its video file, and nothing else's. For a whole
display it says **Record this Mac's audio** and records what all applications
play. It's off by default, and Tinybooth's own sounds are never recorded.

**iPhone and iPad screens.** Plug the phone into your Mac with a cable,
unlock it and tap **Trust** if it asks. It then shows up under **Add Screen**.
Nothing has to be installed on it. It records the phone's own screen at full
resolution, and its sound if you tick the box. Good to know:

- It uses the **Camera** permission, not the screen recording one.
- Switching it on takes about five seconds, and its file starts a second or
  two after the others (`session.json` has the exact time).
- Hold the phone the way you want it before you record: turning it
  while recording hasn't been tested.
- Not listed? Unlock the phone, plug it in again, and give it ten seconds.

### From any app

Recording a tutorial? You don't have to switch to Tinybooth to start and stop:

- Press **⌃⌥⌘R** (Control+Option+Command+R) in any app. Press it again to stop.
- Or click Tinybooth's icon in the menu bar. It turns red and shows the
  recording time while you record, and its menu has **Start Recording** (or
  **Stop Recording**), **Open Tinybooth** and **Quit Tinybooth**.

Tinybooth has to be open, but its window can be behind others or minimized. It
stays there unless something goes wrong, such as an input that isn't connected:
then it comes to the front to tell you. Closing the window quits Tinybooth, as
always.

If you quit while recording (⌘Q, **Quit Tinybooth** or closing the window),
Tinybooth asks **Stop and quit?** first, so you can't end a take by accident.
Quitting from the Dock, logging out and shutting down don't ask. Either way, your
files are finished before Tinybooth closes.

The shortcut needs no extra permission. If another app already has it, the
menu says so, and everything else works as usual. On a crowded menu bar, macOS
may hide the icon; the shortcut still works.

### Phone remote

Start and stop from across the room with your phone. There's no app to install.

1. Click **Phone remote** at the bottom of the window.
2. Scan the code with your phone's camera and open the link. Your phone and
   your Mac need to be on the same Wi-Fi.
3. Tap **Record**. To stop, hold **Stop** for a second and a half, so a stray
   touch doesn't end your take. (Can't hold? Tap it once, then tap the link below it.)

The phone shows the recording time and how every input is doing. If it
locks or loses the Wi-Fi, the recording carries on, and the page catches up
when you return. **Done** closes the window with the code but leaves the
remote on, which also stops your Mac from going to sleep by itself. **Turn off
remote**, or quitting Tinybooth, ends it, and the next code is a new one.

**Safari says "Not Secure".** That's expected: the page comes straight from your
Mac, and an iPhone only trusts encryption set up through the internet.

**Can't connect?** Check that both are on the same Wi-Fi and that no VPN is
on. Guest, office and hotel networks often stop devices from reaching each
other. If macOS asks whether Tinybooth may accept incoming connections, allow
it (System Settings → Network → Firewall).

**Is it safe?** It all stays on your network, and only someone with the code
can use it, to start and stop and to see the names and health of your inputs.
They can't get at your recordings. The connection isn't encrypted, though, so
turn the remote off on networks you don't trust.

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
- **a description of each input.** Click **Add a description…** under its
  name to say what it shows or hears, e.g. "Wide shot of the host and guest".
  It's saved in `session.json` with every recording, so whoever edits it (a
  person or an AI agent) knows what each file is;
- **where recordings go.** Click **saves to …** to change the folder.

Changes are saved automatically. If an input in the profile isn't plugged
in, it's shown as *Not connected*. Recording waits until you plug it in or
switch it off, so a camera can't go missing from a recording unnoticed.
Plugging a camera into a different USB port is fine: Tinybooth finds it by
name. To take an unplugged input out of the profile, hover over it and click
**×**, as with any other input.

Profiles are small JSON files in
`~/Library/Application Support/Tinybooth/profiles/`, shared with the
command line. You can back them up or copy them to another Mac.

### Recording folders

Each recording gets its own folder: `recording_1`, `recording_2`, … Numbers
count up from the highest one already in the folder you save to. The date and
time are in each recording's `session.json`.

### The health light

| Light | Means | What to do |
|-------|-------|------------|
| 🟢 green | Everything the device sends is arriving on time. | Nothing. |
| 🟡 yellow | Struggling: fewer frames than expected (often a camera lowering its frame rate in dim light), the disk falling behind, or a drop in the last 10 seconds. | Add light, use a faster disk, or move the camera to another USB port. |
| 🟡 yellow, **No sound** | A microphone has heard nothing at all for 10 seconds. | Check its mute switch, its cable, and the input volume in System Settings → Sound. |
| 🟡 yellow, **Too loud** | A microphone is so loud that the sound is cut off and distorted. | Turn its gain down or move it away. |
| 🔴 red | Data was lost in the last 3 seconds, the device stopped sending, or it reported an error. | Check the cable and USB hub; see [hardware tips](#hardware-tips-for-multi-camera-setups). |

**No sound** doesn't mind a pause or a quiet room: even those make a faint hiss,
and the warning waits for (almost) nothing at all. It goes away as soon as the
microphone hears something. Some headsets and noise-removal apps send complete
silence whenever nobody talks, so they can show it during a long pause.
**Too loud** stays for 5 seconds, so you notice it. Neither means that data was
lost: they aren't counted as dropouts.

The text next to the light shows what's being captured, for example
`30 fps · 8.1 Mb/s` for a recording camera or `48.0 kHz · 1.5 Mb/s` for a
microphone. A screen shows `up to 30 fps`: macOS only sends a new frame when
something on the screen changes, so a still slide records far fewer, and
nothing is lost. Every dropout during a recording is also counted in the result
window and in `session.json` (`dropouts`, `lost_ms`).

If a microphone loses data while recording, Tinybooth puts silence of the same
length in its file. You'll hear a short hole, but everything after it stays in
sync with the other tracks.

### Time left on the disk

Next to the record button, Tinybooth says roughly how much recording fits on
the disk you save to, such as **About 3 h left**, for the inputs that are
switched on.

- **Before recording** it's a cautious guess from each input's resolution and
  frame rate. Once you record, it moves within a minute or two to what your
  inputs really use, which is often less: the time may well go up at first.
- **Under 30 minutes** you get a yellow warning, and **under 5 minutes** a red
  one. The phone remote and the command line warn you too.
- **Tinybooth never stops a recording for this.** Stop it yourself before the
  disk is full, or make room: the time left catches up within seconds.
- It only refuses to start if the disk is full (less than 20 MB free).
- Free space is counted as in Finder, including what macOS clears out by itself
  when the room is needed.
- Nothing is shown if the free space isn't known, for example because the drive
  isn't plugged in.

### The track sheet

While recording, the window shows a timeline with one track per file, growing
to the right as you record:

- **Cameras and screens** show snapshots of what was recorded. The picture at
  the red line is live.
- **Microphones** show how loud the sound was. A flat track means silence:
  check that the microphone isn't muted. If the sound is silent or too loud,
  the text under the microphone's name says so, but the track gets no mark.
- **A yellow mark** shows where data was lost or the device started
  struggling. It stays after the light goes back to green, so you can see a
  hiccup you missed.

The timeline zooms out by itself during long recordings. Click the folder at
the bottom to open it. Widen the window to see more of each track.

### Previews and performance

Previews are cheap by design. The full-size video goes straight from the
camera to the Mac's hardware encoder and onto disk; Tinybooth never touches
it. For the preview, macOS makes a separate 320-pixel copy of each frame
(about 1/36 of a 1080p frame), and Tinybooth turns 8 of those per second
into a small JPEG (4 per second while recording). If anything about the
preview falls behind, macOS throws away *preview* frames only. The recording
never waits. To be extra careful on a slow Mac, click **Hide previews**
(tracks then show no snapshots).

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
meter for each microphone (or `no sound` or `too loud` in its place), and a
warning when the disk is filling up. Press
**Ctrl+C** to stop. Tinybooth then finishes every file and prints a summary:

```
■ Stopped after 00:42:17
  ✓ cam0-insta360-link-2.mov     1920x1080 · H.264        starts +412 ms
  ✓ mic0-shure-mv7.wav           48 kHz · 1 ch · 2537.1 s starts +21 ms
  …
Saved to ~/Movies/Tinybooth/recording_1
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
    { "label": "cam0", "file": "cam0-insta360-link-2.mov", "start_offset_ms": 412.7,
      "description": "Wide shot of the host and guest", ... },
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
- **Sleep.** While recording, Tinybooth keeps your Mac awake, and its display
  on if you record a screen or application. Closing the lid, choosing Sleep or
  running out of battery still stops it, so plug it in and leave it open.
- **Disk space.** Plan for roughly 2–5 GB per camera per hour, and about
  700 MB per microphone per hour. Tinybooth tells you how much time is
  [left on the disk](#time-left-on-the-disk).

## Permissions (macOS)

The first time you record a camera, microphone or screen, macOS asks for
permission. The permission belongs to the app you run Tinybooth from: the
Tinybooth app itself, or your terminal (Terminal, iTerm, VS Code…) for the
CLI. In the app, an input Tinybooth isn't allowed to use says **No
permission** with an **Allow access…** button: it asks macOS, or, if you
already said no, opens the right page of System Settings. You can also go
there yourself: open **System Settings → Privacy & Security**,
allow the app under **Camera**, **Microphone** or **Screen & System Audio
Recording**, and restart it. **Automation** is only needed to record
windows at a [size you pick](#using-the-app). `tinybooth doctor` shows the current state.

**Allowed, but it still won't record?** macOS may be holding on to the
permission of an older Tinybooth build. Quit Tinybooth, run
`make reset-permissions` (or `tccutil reset All org.tinybooth.desktop`),
open it again and allow access when asked. For the screen, macOS then wants
Tinybooth restarted once more. Apps built with `make bundle` keep their
permissions across rebuilds.
