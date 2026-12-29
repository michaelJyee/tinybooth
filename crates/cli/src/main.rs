//! Entry point of the `tinybooth` binary.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use tinybooth_cli::{Cli, Output, run};
use tinybooth_core::{SettingsStore, Studio};

/// Sets the flag when dropped (i.e. when the worker thread ends, however it ends).
struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    // Ctrl+C once: stop cleanly and finish the files. Twice: quit now.
    let stop = Arc::new(AtomicBool::new(false));
    let handler_flag = stop.clone();
    let _ = ctrlc::set_handler(move || {
        if handler_flag.swap(true, Ordering::SeqCst) {
            eprintln!("\nQuitting without finishing files.");
            std::process::exit(130);
        }
    });

    // Do the work on a background thread and keep the main thread free to
    // service OS events (macOS delivers permission prompts through it).
    let done = Arc::new(AtomicBool::new(false));
    let worker = {
        let done = done.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            // Signals the main thread even if `run` panics.
            let _guard = SetOnDrop(done);
            let studio = Studio::new(tinybooth_platform::backend());
            studio.set_folder_names(SettingsStore::open_default().load().folder_names);
            let mut stdout = std::io::stdout();
            let mut out = Output::terminal(&mut stdout);
            run(
                cli,
                &studio,
                &tinybooth_core::ProfileStore::open_default(),
                &mut out,
                &stop,
            )
        })
    };

    tinybooth_platform::run_main_loop_until(|| done.load(Ordering::SeqCst));

    match worker.join() {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(e)) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
        Err(_) => {
            eprintln!("error: tinybooth crashed");
            ExitCode::FAILURE
        }
    }
}
