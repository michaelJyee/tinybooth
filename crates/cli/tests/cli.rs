//! End-to-end tests of the real `tinybooth` binary, using the fake backend
//! (`TINYBOOTH_FAKE=1`) so no hardware or permissions are needed.

use assert_cmd::Command;
use predicates::prelude::*;
use tinybooth_core::SessionManifest;

fn tinybooth() -> Command {
    let mut cmd = Command::cargo_bin("tinybooth").unwrap();
    cmd.env("TINYBOOTH_FAKE", "1").env("NO_COLOR", "1");
    // Never read or write the real profiles of whoever runs the tests.
    cmd.env(
        "TINYBOOTH_CONFIG_DIR",
        std::env::temp_dir().join("tinybooth-cli-tests-no-profiles"),
    );
    cmd
}

#[test]
fn profiles_uses_its_own_config_folder() {
    let config = tempfile::tempdir().unwrap();
    std::fs::create_dir(config.path().join("profiles")).unwrap();
    std::fs::write(
        config.path().join("profiles/talk.json"),
        r#"{ "name": "Talk", "inputs": [
              { "kind": "microphone", "device_id": "fake-mic-1", "device_name": "USB Microphone A", "name": "Speaker", "on": true } ] }"#,
    )
    .unwrap();
    tinybooth()
        .env("TINYBOOTH_CONFIG_DIR", config.path())
        .arg("profiles")
        .assert()
        .success()
        .stdout(predicate::str::contains("Talk").and(predicate::str::contains("Speaker")));

    let out = tempfile::tempdir().unwrap();
    tinybooth()
        .env("TINYBOOTH_CONFIG_DIR", config.path())
        .args(["record", "--profile", "talk", "-d", "0.2", "-o"])
        .arg(out.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("mic1-speaker.wav"));
}

#[test]
fn help_explains_the_commands() {
    tinybooth()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("devices").and(predicate::str::contains("record")));
}

#[test]
fn record_help_shows_examples() {
    tinybooth()
        .args(["record", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "tinybooth record cam:0 cam:1 cam:2 mic:0 mic:1 mic:2",
        ));
}

#[test]
fn version_flag_works() {
    tinybooth()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn lists_devices() {
    tinybooth()
        .arg("devices")
        .assert()
        .success()
        .stdout(predicate::str::contains("Cameras").and(predicate::str::contains("mic2")));
}

#[test]
fn records_three_cameras_and_three_mics_into_separate_files() {
    let root = tempfile::tempdir().unwrap();
    tinybooth()
        .args([
            "record", "cam:0", "cam:1", "cam:2", "mic:0", "mic:1", "mic:2", "-d", "0.3", "-o",
        ])
        .arg(root.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Saved to"));

    let session = std::fs::read_dir(root.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let manifest = SessionManifest::read(&session).unwrap();
    assert_eq!(manifest.tracks.len(), 6);
    for track in &manifest.tracks {
        assert!(session.join(&track.file).is_file(), "{} exists", track.file);
        assert!(track.error.is_none());
        assert!(track.start_offset_ms.is_some());
    }
    assert!(manifest.duration_ms >= 300.0);
}

#[test]
fn says_what_fits_on_the_disk_and_a_silent_mic_is_no_lost_data() {
    let root = tempfile::tempdir().unwrap();
    tinybooth()
        // In fake mode, mic1 is silent.
        .args(["record", "cam:0", "mic:1", "-d", "0.3", "-o"])
        .arg(root.path())
        .assert()
        .success()
        .stdout(predicate::str::is_match(r"Disk space: (about|over) \d+(\.5)? h left").unwrap());
    let manifest = SessionManifest::read(&root.path().join("recording_1")).unwrap();
    assert_eq!(manifest.tracks.len(), 2);
    for track in &manifest.tracks {
        assert_eq!((track.dropouts, track.lost_ms), (0, 0.0), "{}", track.file);
    }
}

#[test]
fn unknown_source_fails_with_a_hint() {
    let root = tempfile::tempdir().unwrap();
    tinybooth()
        .args(["record", "cam:9", "-o"])
        .arg(root.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("tinybooth devices"));
}

#[test]
fn missing_source_is_a_usage_error() {
    tinybooth().arg("record").assert().code(2);
}
