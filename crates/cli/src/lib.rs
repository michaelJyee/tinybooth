//! The `tinybooth` command-line program, as a library so it can be tested.
//!
//! `main.rs` only wires up the real hardware backend and Ctrl+C handling;
//! everything else lives here and takes its dependencies as parameters
//! (the [`Studio`], an output stream, a stop flag).

pub mod duration;
pub mod ui;

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use tinybooth_core::studio::default_output_root;
use tinybooth_core::{DeviceInfo, DeviceKind, DiskLevel, Profile, ProfileStore, Selector, Studio};

use crate::ui::Style;

/// Record cameras, microphones and screens, each to its own file.
#[derive(Debug, Parser)]
#[command(name = "tinybooth", version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List cameras, microphones and screens you can record
    Devices {
        /// Print machine-readable JSON instead of a table
        #[arg(long)]
        json: bool,
    },

    /// Record one or more sources, each to its own file
    #[command(after_help = "\
SOURCES:
  cam:0        first camera            mic:1       second microphone
  cam          every camera            mic:shure   microphone named like \"shure\"
  screen       every screen            screen:1    second screen

EXAMPLES:
  tinybooth record cam:0 cam:1 cam:2 mic:0 mic:1 mic:2
  tinybooth record screen mic:0 --duration 10m
  tinybooth record cam mic -o ~/Desktop/podcast
  tinybooth record --profile Podcast          (the profile's inputs, names and folder)
  tinybooth record --profile Podcast mic:0    (just mic:0, named as in the profile)")]
    Record {
        /// What to record (see SOURCES below). Run `tinybooth devices` to list them.
        /// Optional with --profile (then the profile's switched-on inputs are used).
        #[arg(value_name = "SOURCE", required_unless_present = "profile")]
        sources: Vec<String>,

        /// Use a saved profile: its inputs, input names and output folder.
        /// Run `tinybooth profiles` to list them.
        #[arg(short, long, value_name = "NAME")]
        profile: Option<String>,

        /// Folder to save into (a new numbered folder is created inside).
        /// Overrides the profile's folder.
        #[arg(short, long, value_name = "DIR")]
        output: Option<PathBuf>,

        /// Stop automatically after this long, e.g. 30s, 10m, 1h30m
        #[arg(short, long, value_name = "TIME", value_parser = duration::parse)]
        duration: Option<Duration>,
    },

    /// List saved profiles (create and edit them in the Tinybooth app)
    Profiles,

    /// Check permissions and devices, and say what to fix
    Doctor,
}

/// Where and how to print.
pub struct Output<'a> {
    pub out: &'a mut dyn Write,
    pub style: Style,
    /// Redraw a live status line (only when attached to a terminal).
    pub live: bool,
}

impl<'a> Output<'a> {
    /// Output for the real terminal.
    pub fn terminal(out: &'a mut dyn Write) -> Self {
        let tty = std::io::stdout().is_terminal();
        let color = tty && std::env::var_os("NO_COLOR").is_none();
        Output {
            out,
            style: Style { color },
            live: tty,
        }
    }
}

/// Run a parsed command. `stop` is set by Ctrl+C.
pub fn run(
    cli: Cli,
    studio: &Studio,
    profiles: &ProfileStore,
    out: &mut Output,
    stop: &AtomicBool,
) -> Result<()> {
    match cli.command {
        Command::Devices { json } => devices(studio, out, json),
        Command::Record {
            sources,
            profile,
            output,
            duration,
        } => {
            let profile = profile.map(|name| profiles.get(&name)).transpose()?;
            record(studio, out, stop, &sources, profile.as_ref(), output, duration)
        }
        Command::Profiles => list_profiles(studio, profiles, out),
        Command::Doctor => doctor(studio, out),
    }
}

fn devices(studio: &Studio, out: &mut Output, json: bool) -> Result<()> {
    let list = studio.devices()?;
    if json {
        let rows: Vec<_> = list
            .iter()
            .map(|d| {
                serde_json::json!({
                    "label": d.label(), "kind": d.kind, "index": d.index,
                    "name": d.name, "id": d.id, "detail": d.detail,
                    "has_audio": d.can_record_audio(),
                    "modes": d.modes.iter().map(|m| m.to_string()).collect::<Vec<_>>(),
                })
            })
            .collect();
        writeln!(out.out, "{}", serde_json::to_string_pretty(&rows)?)?;
    } else {
        write!(out.out, "{}", ui::devices(&list, out.style))?;
    }
    Ok(())
}

fn list_profiles(studio: &Studio, store: &ProfileStore, out: &mut Output) -> Result<()> {
    let profiles = store.list()?;
    // Unplugged devices just show as "not connected"; no devices at all is fine too.
    let devices = studio.devices().unwrap_or_default();
    let rows: Vec<_> = profiles.iter().map(|p| (p, p.resolve(&devices))).collect();
    let active = store.active_name();
    write!(
        out.out,
        "{}",
        ui::profiles(&rows, active.as_deref(), store.dir(), out.style)
    )?;
    Ok(())
}

/// The devices to record: from the sources given, the profile, or both.
fn choose_devices(studio: &Studio, sources: &[String], profile: Option<&Profile>) -> Result<Vec<DeviceInfo>> {
    let all = studio.devices()?;
    if sources.is_empty() {
        let profile = profile.context("say what to record, or use --profile")?;
        return Ok(profile.recording_devices(&all)?);
    }
    let selectors = sources
        .iter()
        .map(|s| s.parse::<Selector>())
        .collect::<Result<Vec<_>, _>>()?;
    let chosen = studio.resolve(&selectors)?;
    let Some(profile) = profile else {
        return Ok(chosen);
    };
    // Give the chosen devices the names they have in the profile.
    let named = profile.name_devices(&all);
    Ok(chosen
        .into_iter()
        .map(|d| {
            named
                .iter()
                .find(|n| n.id == d.id && n.kind == d.kind)
                .cloned()
                .unwrap_or(d)
        })
        .collect())
}

fn record(
    studio: &Studio,
    out: &mut Output,
    stop: &AtomicBool,
    sources: &[String],
    profile: Option<&Profile>,
    output: Option<PathBuf>,
    duration: Option<Duration>,
) -> Result<()> {
    let devices = choose_devices(studio, sources, profile)?;
    let root = output
        .or_else(|| profile.map(Profile::output_root))
        .unwrap_or_else(default_output_root);

    let dir = studio.start_with_profile(&devices, &root, profile.map(|p| p.name.clone()))?;
    let until = duration.map(humanize);
    write!(
        out.out,
        "{}",
        ui::recording_header(&dir, &devices, until.as_deref(), out.style)
    )?;
    // The worst disk warning printed so far.
    let mut warned = DiskLevel::Fine;
    if let Some(disk) = studio.status().disk {
        writeln!(out.out, "{}", ui::disk_space(&disk, out.style))?;
        warned = disk.level;
    }
    out.out.flush()?;

    let began = Instant::now();
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    while !stop.load(Ordering::SeqCst) && duration.is_none_or(|d| began.elapsed() < d) {
        std::thread::sleep(Duration::from_millis(50));
        if last_draw.elapsed() >= Duration::from_millis(100) {
            last_draw = Instant::now();
            let status = studio.status();
            if status.busy {
                continue;
            }
            let low_disk = status.disk.filter(|d| d.level > DiskLevel::Fine);
            if out.live {
                let line = ui::status_line(status.elapsed_ms, &status.tracks, out.style);
                let warning = low_disk.map(|d| format!("  {}", ui::disk_space(&d, out.style)));
                // \r returns to the line start; \x1b[K clears the rest of it.
                write!(out.out, "\r{line}{}\x1b[K", warning.unwrap_or_default())?;
                out.out.flush()?;
            } else if let Some(disk) = low_disk.filter(|d| d.level > warned) {
                // No status line, say in a log file: once per kind of warning.
                writeln!(out.out, "{}", ui::disk_space(&disk, out.style))?;
                out.out.flush()?;
                warned = disk.level;
            }
        }
    }
    if out.live {
        write!(out.out, "\r\x1b[K")?;
    }
    writeln!(out.out, "{}", out.style.dim("Finishing files…"))?;
    let report = studio.stop()?;
    write!(out.out, "{}", ui::summary(&report, out.style))?;
    let problems = report.problems();
    if !problems.is_empty() {
        bail!(
            "{} track(s) had problems: {}",
            problems.len(),
            problems.join("; ")
        );
    }
    Ok(())
}

fn humanize(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 60.0 {
        format!("{s:.0}s")
    } else {
        ui::clock(d.as_millis() as u64)
    }
}

fn doctor(studio: &Studio, out: &mut Output) -> Result<()> {
    let style = out.style;
    writeln!(out.out, "{}", style.bold("Permissions"))?;
    for kind in DeviceKind::ALL {
        write!(
            out.out,
            "{}",
            ui::permission_line(kind, studio.backend().permission(kind), style)
        )?;
    }

    writeln!(out.out, "\n{}", style.bold("Devices"))?;
    let list = studio.devices().context("listing devices")?;
    for kind in DeviceKind::ALL {
        let n = list.iter().filter(|d| d.kind == kind).count();
        writeln!(out.out, "  {:<14}{n}", kind.heading())?;
    }

    writeln!(out.out, "\n{}", style.bold("Output folder"))?;
    let root = default_output_root();
    let writable = std::fs::create_dir_all(&root).is_ok() && tempfile_probe(&root);
    writeln!(
        out.out,
        "  {} {}",
        if writable {
            style.green("✓")
        } else {
            style.red("✗")
        },
        ui::tilde(&root)
    )?;

    if cfg!(target_os = "macos") {
        writeln!(
            out.out,
            "\n{}",
            style.dim(
                "Tip: on macOS permissions belong to the app running Tinybooth (your terminal or the Tinybooth app)."
            )
        )?;
    }
    Ok(())
}

fn tempfile_probe(dir: &std::path::Path) -> bool {
    let probe = dir.join(".tinybooth-write-test");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinybooth_core::fake::FakeBackend;

    fn studio() -> Studio {
        Studio::new(Box::new(FakeBackend::demo()))
    }

    fn run_with(store: &ProfileStore, args: &[&str]) -> (Result<()>, String) {
        run_on(&studio(), store, args)
    }

    fn run_on(studio: &Studio, store: &ProfileStore, args: &[&str]) -> (Result<()>, String) {
        let cli = Cli::try_parse_from(std::iter::once("tinybooth").chain(args.iter().copied())).unwrap();
        let mut buf = Vec::new();
        let result = {
            let mut out = Output {
                out: &mut buf,
                style: Style::PLAIN,
                live: false,
            };
            run(cli, studio, store, &mut out, &AtomicBool::new(false))
        };
        (result, String::from_utf8(buf).unwrap())
    }

    fn run_args(args: &[&str]) -> (Result<()>, String) {
        let config = tempfile::tempdir().unwrap();
        run_with(&ProfileStore::new(config.path()), args)
    }

    /// A profile store holding "Podcast": cam0 = Host, cam1 = Guest, mic0 = Host.
    fn podcast_store(dir: &std::path::Path, folder: &std::path::Path) -> ProfileStore {
        let store = ProfileStore::new(dir);
        let devices = studio().devices().unwrap();
        let mut p = Profile::new("Podcast");
        p.folder = Some(folder.display().to_string());
        for (i, name) in [(0, "Host"), (1, "Guest"), (3, "Host")] {
            p.set_on(&devices[i], &devices, true);
            p.set_name(&devices[i], &devices, Some(name));
        }
        store.save(&p).unwrap();
        store.set_active("Podcast").unwrap();
        store.create("Screen tutorial", None).unwrap();
        store
    }

    #[test]
    fn records_a_profile_with_its_names_and_folder() {
        let config = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let store = podcast_store(config.path(), folder.path());
        let (result, text) = run_with(&store, &["record", "--profile", "podcast", "-d", "0.2"]);
        result.unwrap();
        assert!(text.contains("cam0    Host (Built-in Camera)"), "{text}");
        assert!(text.contains("✓ cam0-host.mov"), "{text}");
        assert!(text.contains("✓ cam1-guest.mov"), "{text}");
        assert!(text.contains("✓ mic0-host.wav"), "{text}");
        let session = std::fs::read_dir(folder.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let manifest = tinybooth_core::SessionManifest::read(&session).unwrap();
        assert_eq!(manifest.profile.as_deref(), Some("Podcast"));
        assert_eq!(manifest.tracks.len(), 3);
    }

    #[test]
    fn sources_plus_profile_records_only_those_but_named() {
        let config = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let store = podcast_store(config.path(), folder.path());
        let out_dir = other.path().to_str().unwrap();
        let (result, text) = run_with(
            &store,
            &[
                "record", "-p", "Podcast", "cam:1", "mic:2", "-o", out_dir, "-d", "0.1",
            ],
        );
        result.unwrap();
        assert!(text.contains("✓ cam1-guest.mov"), "{text}");
        assert!(
            text.contains("✓ mic2-usb-microphone-b.wav"),
            "unnamed input: {text}"
        );
        assert_eq!(
            std::fs::read_dir(other.path()).unwrap().count(),
            1,
            "-o wins over the profile folder"
        );
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn unknown_profile_is_a_helpful_error() {
        let (result, _) = run_args(&["record", "--profile", "nope"]);
        let err = result.unwrap_err().to_string();
        assert!(err.contains("no profile called \u{201c}nope\u{201d}"), "{err}");
        assert!(err.contains("tinybooth profiles"), "{err}");
    }

    #[test]
    fn lists_profiles() {
        let config = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let store = podcast_store(config.path(), folder.path());
        let (result, text) = run_with(&store, &["profiles"]);
        result.unwrap();
        assert!(text.contains("* Podcast"), "active one is marked: {text}");
        assert!(text.contains("cam1    Guest     USB Camera A"), "{text}");
        assert!(text.contains("  Screen tutorial"), "{text}");
        assert!(text.contains("nothing switched on"), "{text}");

        let (result, text) = run_args(&["profiles"]);
        result.unwrap();
        assert!(text.contains("No profiles yet"), "{text}");
    }

    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn record_requires_a_source() {
        let err = Cli::try_parse_from(["tinybooth", "record"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn duration_flag_is_validated() {
        let err = Cli::try_parse_from(["tinybooth", "record", "mic", "-d", "soon"]).unwrap_err();
        assert!(err.to_string().contains("not a duration"));
        let ok = Cli::try_parse_from(["tinybooth", "record", "mic", "-d", "1m"]).unwrap();
        assert!(
            matches!(ok.command, Command::Record { duration: Some(d), .. } if d == Duration::from_secs(60))
        );
    }

    #[test]
    fn devices_prints_table() {
        let (result, text) = run_args(&["devices"]);
        result.unwrap();
        assert!(text.contains("cam2    USB Camera B"));
        assert!(text.contains("screen0 Built-in Display"));
    }

    #[test]
    fn devices_json_is_parseable() {
        let (result, text) = run_args(&["devices", "--json"]);
        result.unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[3]["label"], "mic0");
        assert_eq!(rows[3]["kind"], "microphone");
    }

    #[test]
    fn records_for_a_duration() {
        let dir = tempfile::tempdir().unwrap();
        let out_dir = dir.path().to_str().unwrap();
        let (result, text) = run_args(&["record", "cam:0", "mic", "-o", out_dir, "-d", "0.2"]);
        result.unwrap();
        assert!(text.contains("● Recording to"));
        assert!(text.contains("✓ cam0-built-in-camera.mov"), "{text}");
        assert!(text.contains("✓ mic2-usb-microphone-b.wav"), "{text}");
        let sessions: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(sessions.len(), 1);
    }

    #[test]
    fn says_how_much_fits_on_the_disk() {
        let record_with = |free| {
            let dir = tempfile::tempdir().unwrap();
            let studio = Studio::new(Box::new(FakeBackend::demo().with_free_space(free)));
            let store = ProfileStore::new(dir.path().join("config"));
            let folder = dir.path().join("out");
            let args = ["record", "cam:0", "-d", "0.2", "-o", folder.to_str().unwrap()];
            let (result, text) = run_on(&studio, &store, &args);
            (result, text, folder.exists())
        };
        let (result, text, _) = record_with(20_000_000_000);
        result.unwrap();
        assert!(text.contains("\nDisk space: about 3.5 h left\n"), "{text}");
        let (result, text, _) = record_with(1_000_000_000);
        result.unwrap();
        assert!(text.contains("\n⚠ Disk space: about 10 min left\n"), "{text}");
        assert_eq!(text.matches("Disk space").count(), 1, "{text}");

        let (result, text, folder_made) = record_with(0);
        assert!(result.unwrap_err().to_string().contains("the disk is full"));
        assert!(!text.contains("Recording to") && !folder_made, "{text}");
    }

    #[test]
    fn stops_when_flag_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let cli = Cli::try_parse_from(["tinybooth", "record", "mic:0", "-o", dir.path().to_str().unwrap()])
            .unwrap();
        let mut buf = Vec::new();
        let mut out = Output {
            out: &mut buf,
            style: Style::PLAIN,
            live: false,
        };
        // Already "Ctrl+C'd": records, then stops right away.
        let config = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(config.path());
        run(cli, &studio(), &store, &mut out, &AtomicBool::new(true)).unwrap();
        assert!(String::from_utf8(buf).unwrap().contains("■ Stopped"));
    }

    #[test]
    fn bad_sources_fail_before_recording() {
        let dir = tempfile::tempdir().unwrap();
        let out_dir = dir.path().to_str().unwrap();
        let (result, _) = run_args(&["record", "cam:7", "-o", out_dir]);
        assert!(result.unwrap_err().to_string().contains("no camera matches `7`"));
        let (result, _) = run_args(&["record", "speaker", "-o", out_dir]);
        assert!(result.unwrap_err().to_string().contains("unknown device type"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn doctor_reports_everything() {
        let (result, text) = run_args(&["doctor"]);
        result.unwrap();
        assert!(text.contains("✓ Cameras"));
        assert!(text.contains("Microphones   3"));
        assert!(text.contains("Output folder"));
    }

    #[test]
    fn humanize_durations() {
        assert_eq!(humanize(Duration::from_secs(10)), "10s");
        assert_eq!(humanize(Duration::from_secs(600)), "00:10:00");
    }
}
