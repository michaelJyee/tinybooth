<p align="center">
  <img src="app/icons/icon-animated.svg" width="96" alt="">
</p>

<h1 align="center">Tinybooth</h1>

<p align="center">
  Record several cameras, microphones and screens at once.<br>
  <b>Each one goes to its own file</b>, ready to edit.
</p>

<p align="center">
  <img src="docs/images/recording.gif" alt="Animation: pressing Record in Tinybooth starts two cameras, two microphones and a screen. Their tracks fill up while a separate file for each appears in the recording's folder. Pressing Stop shows that all five were saved">
</p>

A free, open-source recorder for podcasts, interviews and screen tutorials.
No scenes or layouts to set up: pick your sources, press record, and get
clean separate files.

<p align="center">
  <img src="docs/images/tracks.svg" alt="Two cameras, two microphones and a screen each go through Tinybooth into their own file: cam0-host.mov, cam1-guest.mov, mic0-host.wav, mic1-guest.wav and screen0-slides.mov">
</p>

## Install

You need a Mac with Apple Silicon (M1 or later) and macOS 14 or later (15 to
record screens). Paste this into **Terminal**:

```sh
curl -fsSL https://raw.githubusercontent.com/michaelJyee/tinybooth/master/install.sh | bash
```

Run it again to update. ([Read the script](install.sh).)

**Or with Homebrew:**

```sh
brew tap michaeljyee/tinybooth https://github.com/michaelJyee/tinybooth && brew install --cask michaeljyee/tinybooth/tinybooth
```

See the [Homebrew guide](docs/GUIDE.md#install-with-homebrew) for updating
and uninstalling, or download the zip from
[Releases](https://github.com/michaelJyee/tinybooth/releases).

## Use it

1. Click **Add Camera**, **Add Microphone** or **Add Screen** and pick your
   inputs. macOS asks for permission the first time.
2. Press the red button (or the space bar) to record. In another app? Press
   **⌃⌥⌘R** (Control+Option+Command+R), or use Tinybooth's icon in the menu bar.
3. Press it again to stop. Your files are ready:

```
~/Movies/Podcast/recording_1/
  cam0-host.mov
  cam1-guest.mov
  mic0-host.wav
  mic1-guest.wav
  screen0-slides.mov
  session.json        ← what each file is and when it started, to line them up
```

Give each input a name ("Host") and a description ("Wide shot of the
host and guest"). Both go into `session.json`, so whoever edits the recording, person or
AI agent, knows what's in each file.

### Record an app at the size you need

Switch on an app or a window and pick a size: 1080p, 720p, vertical for Shorts
and Reels, square or 4:3. Tinybooth resizes the real window to that shape, so
the video has no black bars. macOS asks once per app.

<p align="center">
  <img src="docs/images/window-size.gif" alt="Animation: choosing 1920×1080, 1080×1080 and then 1080×1920 for Safari in Tinybooth. Each time, the Safari window changes to that shape">
</p>

Some apps, such as Zoom and Slack, can't be resized automatically. Tinybooth
says so and shows the size they'll record at.

### Record your iPhone or iPad

Record the phone's own screen, with nothing to install on it:

1. Plug it into your Mac with a cable, unlock it, and tap **Trust** if it asks.
2. In Tinybooth, click **Add Screen** and pick it under **iPhone and iPad**.
   macOS asks for *camera* permission: that's how it treats a phone's screen.
3. Give it about five seconds to connect. Tick **Record audio from…** if you
   want its sound too, then press record.

Hold the phone the way you want it (upright or sideways) before you start.
Not showing up? See the [guide](docs/GUIDE.md#using-the-app).

### Use your phone as a remote

Start and stop from across the room, with no app to install:

1. Click **Phone remote** at the bottom of the window.
2. Scan the code with your phone's camera and open the link. Both need to be
   on the same Wi-Fi.
3. Tap **Record**. To stop, hold **Stop** for a moment.

<p align="center">
  <img src="docs/images/phone-remote.gif" alt="Animation: a phone scans the QR code in the Phone remote window on the Mac, and the code turns green. Tapping Record on the phone starts recording on the Mac. Holding Stop ends it, and both show that five files were saved">
</p>

The phone warns you if an input has trouble, tells you when your files are
saved, and never pretends to know more than it does: if it loses the Wi-Fi, your
Mac simply keeps recording.

It's a page served by your own Mac, so nothing goes through the internet, and
your recordings can't be reached from it. Safari says "Not Secure"; the
[guide](docs/GUIDE.md#phone-remote) explains why, and what to do if it can't
connect.

## Features

- **Screens, apps, single windows or a plugged-in iPhone**, each recorded to
  its own file, with its sound if you like.
- **Windows in the [size you need](#record-an-app-at-the-size-you-need):**
  1080p, vertical or square. Tinybooth resizes the window for you.
- **Profiles** remember your inputs, their names and where recordings go.
- **A health light for every input** shows trouble while you can still fix it.
- **Shows how much recording time is left** on your disk, and warns before it's full.
- **Your phone as a [remote](#use-your-phone-as-a-remote).** Scan a code to
  start and stop over Wi-Fi, no app needed.
- **Start and stop from any app** with ⌃⌥⌘R, and see the recording time in
  the menu bar.
- **Easy to sync.** Every track is timed against one shared clock.
- **Light on your Mac.** Video is encoded in hardware.
- **Crash-tolerant.** A crash or power cut loses seconds, not the session.
- **A command line too:** `tinybooth record cam mic`.

<p align="center">
  <img src="docs/images/add-screen.gif" width="600" alt="Animation: in the Add screen capture dialog, an external display, a plugged-in iPhone and Safari are ticked, then added to the profile together">
</p>

## Learn more

- [Guide](docs/GUIDE.md): the app, the command line, syncing tracks, hardware
  tips and fixing permissions
- [Developing](docs/DEVELOPMENT.md): tests, fake devices and releases
- [How it works](docs/ARCHITECTURE.md): the code explained, even if you're new
  to Rust

### Build it yourself

You need [Rust](https://rustup.rs) 1.85 or newer and Xcode's command-line
tools (`xcode-select --install`).

```sh
git clone https://github.com/michaelJyee/tinybooth && cd tinybooth
make app           # run the desktop app
make install-cli   # install the `tinybooth` command
```

## Roadmap

Windows and Linux (microphones already work there; cameras, screens and the
app are next), and longer audio files (over ~6 hours
per mic).

## License

[Apache License 2.0](LICENSE). Contributions are accepted under the same
license.
