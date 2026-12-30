# Developing Tinybooth

Common tasks have `make` shortcuts. Run `make` on its own to list them all:

```sh
make app-fake     # run the app with pretend devices
make test         # the Rust tests, no hardware needed (≈220 tests)
make test-ui      # the window and the phone remote, in a browser (needs Node.js)
make test-hw      # the tests that talk to real cameras and mics
make check        # format check, lint and the Rust tests (run before pushing)
make bundle       # build Tinybooth.app and a .dmg
make install-app  # …and copy Tinybooth.app into /Applications
```

The plain `cargo` equivalents are `cargo test --workspace`, `cargo clippy
--workspace --all-targets` and `cargo fmt`.

- **Fake devices.** `TINYBOOTH_FAKE=1 cargo run -p tinybooth-app` (or
  `-p tinybooth-cli`) uses pretend cameras and microphones. You can try
  everything without permissions or hardware.
- **Tests on GitHub.** Every push to `master` and every pull request runs
  `make check` and `make test-ui` on a Mac (`.github/workflows/tests.yml`), and
  a release is only built if they pass. GitHub's Macs have no camera, so before
  a release also run `make test-hw`, record a few minutes with real devices,
  unplug one while recording, and try the phone remote with an iPhone.
- **Browser tests** are in `app/ui-tests`. The window runs with the pretend
  Rust side of the UI preview (`app/ui-dev/mock-tauri.js`), and the phone's page
  with a pretend Mac.
- **UI without Rust.** `tools/preview-ui.sh` builds a browser-only preview of
  the app's interface with fake devices. Open the printed file in any browser.
- **README screenshots.** `tools/make-screenshots.sh` remakes them from that
  preview (needs Google Chrome). `node tools/make-illustration.mjs` remakes
  the "each track gets its own file" picture.
- **New to Rust?** [`docs/ARCHITECTURE.md`](ARCHITECTURE.md) explains
  how the project fits together and the Rust you need to read it.

```
crates/
  core/       platform-independent logic: sessions, clock, files, manifest
  audio/      microphones on every OS (cpal → WAV)
  macos/      cameras and screens on macOS (AVFoundation, ScreenCaptureKit)
  platform/   picks the right backends for the current OS
  cli/        the `tinybooth` command
app/          the desktop app (Tauri: Rust + a small HTML/CSS/JS UI)
docs/         guide, architecture and these notes
```

## Making a release

1. Set the new version in `app/tauri.conf.json` and `Cargo.toml`, and commit.
2. Tag it and push the tag: `git tag v0.2.0 && git push origin v0.2.0`.

The **Release** GitHub Action builds the app on a Mac, zips it
(`make zip` does the same locally) and publishes the release with the zip
attached. To try the build without releasing, run the workflow by hand from
the Actions tab: the zip is attached to the run instead.

It then updates the Homebrew cask, [`Casks/tinybooth.rb`](../Casks/tinybooth.rb)
(written by `tools/homebrew-cask.sh`), and commits it to `master`: this
repository is also the Homebrew tap.
