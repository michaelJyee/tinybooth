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
use tinybooth_core::{DeviceKind, Selector, Studio};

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
  tinybooth record cam mic -o ~/Desktop/podcast")]
    Record {
        /// What to record (see SOURCES below). Run `tinybooth devices` to list them.
        #[arg(value_name = "SOURCE", required = true)]
        sources: Vec<String>,

        /// Folder to save into (a new timestamped folder is created inside)
        #[arg(short, long, value_name = "DIR")]
        output: Option<PathBuf>,

        /// Stop automatically after this long, e.g. 30s, 10m, 1h30m
        #[arg(short, long, value_name = "TIME", value_parser = duration::parse)]
        duration: Option<Duration>,
    },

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
pub fn run(cli: Cli, studio: &Studio, out: &mut Output, stop: &AtomicBool) -> Result<()> {
    match cli.command {
        Command::Devices { json } => devices(studio, out, json),
        Command::Record {
            sources,
            output,
            duration,
        } => record(studio, out, stop, &sources, output, duration),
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
                })
            })
            .collect();
        writeln!(out.out, "{}", serde_json::to_string_pretty(&rows)?)?;
    } else {
        write!(out.out, "{}", ui::devices(&list, out.style))?;
    }
    Ok(())
}

fn record(
    studio: &Studio,
    out: &mut Output,
    stop: &AtomicBool,
    sources: &[String],
    output: Option<PathBuf>,
    duration: Option<Duration>,
) -> Result<()> {
    let selectors = sources
        .iter()
        .map(|s| s.parse::<Selector>())
        .collect::<Result<Vec<_>, _>>()?;
    let devices = studio.resolve(&selectors)?;
    let root = output.unwrap_or_else(default_output_root);

    let dir = studio.start(&devices, &root)?;
    let until = duration.map(humanize);
    write!(
        out.out,
        "{}",
        ui::recording_header(&dir, &devices, until.as_deref(), out.style)
    )?;
    out.out.flush()?;

    let began = Instant::now();
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    while !stop.load(Ordering::SeqCst) && duration.is_none_or(|d| began.elapsed() < d) {
        std::thread::sleep(Duration::from_millis(50));
        if out.live && last_draw.elapsed() >= Duration::from_millis(100) {
            last_draw = Instant::now();
            let status = studio.status();
            let meters: Vec<(String, f32)> = status
                .tracks
                .iter()
                .filter_map(|t| t.meter.map(|m| (t.label.clone(), m)))
                .collect();
            // \r returns to the line start; \x1b[K clears the rest of it.
            write!(
                out.out,
                "\r{}\x1b[K",
                ui::status_line(status.elapsed_ms, &meters, out.style)
            )?;
            out.out.flush()?;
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

    fn run_args(args: &[&str]) -> (Result<()>, String) {
        let cli = Cli::try_parse_from(std::iter::once("tinybooth").chain(args.iter().copied())).unwrap();
        let mut buf = Vec::new();
        let result = {
            let mut out = Output {
                out: &mut buf,
                style: Style::PLAIN,
                live: false,
            };
            run(cli, &studio(), &mut out, &AtomicBool::new(false))
        };
        (result, String::from_utf8(buf).unwrap())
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
        run(cli, &studio(), &mut out, &AtomicBool::new(true)).unwrap();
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
