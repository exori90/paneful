//! paneful: with no arguments it opens the window; with a command it runs it and exits,
//! so a preset can be put behind a shortcut (`paneful apply Coding`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};

use paneful::config::{self, Config};
use paneful::engine::{self, ApplyOptions, CaptureOptions, Outcome};
use paneful::platform;

#[derive(Parser)]
#[command(version, about = "Save your app windows across all your monitors as presets, and put them back")]
struct Cli {
    /// Presets file to use instead of the default one.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Open the window with made-up screens and apps, without touching real ones.
    #[arg(long)]
    demo: bool,
    /// Run in the tray for hotkeys, without a window.
    #[arg(long)]
    background: bool,
    /// With --background: Windows just started, apply the startup preset.
    #[arg(long, requires = "background")]
    startup: bool,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// List the saved presets.
    List,
    /// Put the windows where a preset says.
    Apply {
        name: String,
        /// Don't start apps that aren't running.
        #[arg(long)]
        no_launch: bool,
        /// Only say what would happen.
        #[arg(long)]
        dry_run: bool,
    },
    /// Save your current setup as a preset: open windows, where they are, and browser tabs.
    Capture {
        name: String,
        /// Only these programs, e.g. `--only chrome.exe --only Code.exe`.
        #[arg(long)]
        only: Vec<String>,
        /// Leave these programs out.
        #[arg(long)]
        exclude: Vec<String>,
    },
    /// Delete a preset.
    Delete { name: String },
    /// Show the connected monitors.
    Monitors,
    /// Show the open windows paneful can move.
    Windows,
    /// Print where the presets file is.
    Path,
    /// Turn running in the background (tray icon, hotkeys, startup preset) on or off.
    Background {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
}

fn main() -> ExitCode {
    // The background app has no window and nothing to print.
    if std::env::args_os().len() > 1 && !std::env::args().any(|a| a == "--background") {
        platform::attach_console();
    }
    let cli = Cli::parse();
    let path = cli.config.clone().unwrap_or_else(config::default_path);
    let result = match cli.command {
        None if cli.background => background(path, cli.startup),
        None => paneful::ui::run(path, cli.demo).map_err(|e| anyhow::anyhow!("{e}")),
        Some(cmd) => run(cmd, path),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("paneful: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cmd: Cmd, path: PathBuf) -> Result<()> {
    let mut cfg = config::load(&path)?;
    match cmd {
        Cmd::Path => println!("{}", path.display()),
        Cmd::Background { state } => {
            let on = state == "on";
            cfg.settings.run_in_background = on;
            // The background app reads the setting when it starts, and quits when it sees it off.
            config::save(&path, &cfg)?;
            platform::set_start_with_windows(on)?;
            if on && !platform::background_running() {
                platform::start_background()?;
            }
        }
        Cmd::List => {
            if cfg.presets.is_empty() {
                println!("No presets yet. Save one with `paneful capture <name>`.");
            }
            for p in &cfg.presets {
                println!("{:<24} {} window(s)", p.name, p.windows.len());
            }
        }
        Cmd::Delete { name } => {
            if !cfg.remove(&name) {
                bail!("no preset called {name:?}");
            }
            config::save(&path, &cfg)?;
            println!("Deleted {name}.");
        }
        Cmd::Capture { name, only, exclude } => {
            let desktop = platform::native()?;
            let preset = engine::capture(&*desktop, &name, &CaptureOptions { only, exclude, include_minimized: false })?;
            let n = preset.windows.len();
            let tabs: usize = preset.windows.iter().map(|w| w.tabs.len()).sum();
            let note = engine::missing_tabs_note(&preset);
            cfg.upsert(preset);
            config::save(&path, &cfg)?;
            engine::forget_windows(&config::remember_path(&path), &name);
            println!("Saved {n} window(s) and {tabs} browser tab(s) as {name}.");
            if let Some(note) = note {
                println!("{note}");
            }
        }
        Cmd::Apply { name, no_launch, dry_run } => {
            let preset = cfg.preset(&name).ok_or_else(|| anyhow::anyhow!("no preset called {name:?}"))?.clone();
            let desktop = platform::native()?;
            let outcomes = engine::apply(&*desktop, &preset, &apply_options(&cfg, &path, no_launch, dry_run))?;
            for o in &outcomes {
                println!("{o}");
            }
            if outcomes.iter().any(|o| matches!(o, Outcome::Failed { .. })) {
                bail!("some windows could not be moved");
            }
        }
        Cmd::Monitors => {
            let desktop = platform::native()?;
            for (i, m) in desktop.monitors()?.iter().enumerate() {
                let b = m.bounds;
                let main = if m.primary { "  (main)" } else { "" };
                println!("{i}  {:<16} {}x{} at {},{}{main}", m.device, b.width, b.height, b.x, b.y);
            }
        }
        Cmd::Windows => {
            let desktop = platform::native()?;
            for w in desktop.windows()? {
                let r = w.rect;
                println!("{:<24} {:>5},{:<5} {:>5}x{:<5} {:?}  {}", w.exe_name(), r.x, r.y, r.width, r.height, w.state, w.title);
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn background(path: PathBuf, startup: bool) -> Result<()> {
    paneful::background::run(path, startup)
}

#[cfg(not(windows))]
fn background(_: PathBuf, _: bool) -> Result<()> {
    bail!("running in the background only works on Windows so far")
}

fn apply_options(cfg: &Config, path: &Path, no_launch: bool, dry_run: bool) -> ApplyOptions {
    ApplyOptions {
        remember: Some(config::remember_path(path)),
        launch: cfg.settings.launch_missing && !no_launch,
        launch_timeout: Duration::from_secs(cfg.settings.launch_timeout_secs),
        snap: cfg.settings.snap,
        dry_run,
        ..Default::default()
    }
}
