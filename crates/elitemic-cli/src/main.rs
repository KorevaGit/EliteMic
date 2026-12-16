mod offline;
#[cfg(unix)]
mod linux;
#[cfg(unix)]
use linux as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use elitemic_dsp::Params;
use elitemic_host::link::{Link, Snapshot};
use elitemic_host::settings::Settings;

#[derive(Parser)]
#[command(name = "elitemic", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Write the error, if any, to this file (used by the window when it runs us elevated)
    #[cfg(windows)]
    #[arg(long, global = true, hide = true)]
    report: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// List microphones that can be filtered
    Sources,
    /// Show where the filter is installed and its live levels
    Status,
    /// Put the filter on a microphone (reloads it if it is already on)
    On {
        #[command(flatten)]
        target: platform::OnArgs,
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// Take the filter off
    Off {
        #[command(flatten)]
        args: platform::OffArgs,
    },
    /// Make the filtered microphone the system default
    Default,
    /// Forget the learned speaker; call it when a new person puts the headset on
    Reset,
    /// Print live levels until interrupted
    Monitor,
    /// Collect everything needed to see why a machine does not filter (Windows build, effect
    /// registration of every microphone, the filter's log) into one text file
    #[cfg(windows)]
    Diagnose {
        /// Print the report instead of saving it to the desktop
        #[arg(long)]
        print: bool,
    },
    /// Run the filter over a 48 kHz WAV file
    Process {
        input: PathBuf,
        output: PathBuf,
        /// Write per-frame VAD, level and gate state to a CSV file
        #[arg(long)]
        trace: Option<PathBuf>,
        #[command(flatten)]
        filter: FilterArgs,
    },
}

/// Filter settings; anything not given comes from the saved settings.
#[derive(Args, Clone, Copy)]
pub struct FilterArgs {
    /// Speech probability needed to open the gate, percent; 0 disables the gate [default: 50]
    #[arg(long)]
    vad: Option<f32>,
    /// Speech quieter than this level never opens the gate, dBFS [default: -45]
    #[arg(long, allow_negative_numbers = true)]
    floor: Option<f32>,
    /// How far below the learned speaker level a voice may be and still pass, dB [default: 12]
    #[arg(long)]
    margin: Option<f32>,
    /// How long the gate stays open after speech, ms [default: 200]
    #[arg(long)]
    hold: Option<f32>,
    /// Attenuation while the gate is closed, dB [default: 60]
    #[arg(long)]
    attenuation: Option<f32>,
    /// How fast the learned level drops while speech is being rejected, dB/s; 0 never drops [default: 0.2]
    #[arg(long)]
    recovery: Option<f32>,
}

impl FilterArgs {
    pub fn params(&self, base: Params) -> Params {
        Params {
            vad_threshold: self.vad.map_or(base.vad_threshold, |v| v / 100.0),
            floor_db: self.floor.unwrap_or(base.floor_db),
            margin_db: self.margin.unwrap_or(base.margin_db),
            hold_ms: self.hold.unwrap_or(base.hold_ms),
            attenuation_db: self.attenuation.unwrap_or(base.attenuation_db),
            recovery_db_per_s: self.recovery.unwrap_or(base.recovery_db_per_s),
        }
    }
}

pub fn db(v: Option<f32>) -> String {
    v.map_or("—".into(), |v| format!("{v:.1} dB"))
}

/// Returns a fresh snapshot only if the filter is processing audio right now.
fn live_snapshot(link: &Link) -> Option<Snapshot> {
    let before = link.snapshot().frames;
    thread::sleep(Duration::from_millis(120));
    let snap = link.snapshot();
    (snap.frames != before).then_some(snap)
}

/// The live part of `status`, shared by both platforms.
pub fn print_filter(idle: &str) {
    let Ok(link) = Link::open() else {
        println!("filter: no link file ({})", elitemic_host::link::default_path().display());
        return;
    };
    match live_snapshot(&link) {
        Some(s) => println!(
            "filter: {}, speaker {}, threshold {:.1} dB, now {:.1} dB {}",
            if s.bypassed { "bypassed" } else { "active" },
            db(s.speaker_db),
            s.threshold_db,
            s.level_db,
            if s.open { "(passing)" } else { "(muted)" }
        ),
        None => println!("filter: idle ({idle})"),
    }
    let s = link.snapshot();
    println!("filter instances: {}, activations: {}", s.instances, s.activations);
}

fn monitor() -> Result<()> {
    let link = Link::open().context("cannot open the link file")?;
    let mut last = link.snapshot().frames;
    loop {
        thread::sleep(Duration::from_millis(250));
        let s = link.snapshot();
        if s.frames == last {
            println!("idle");
            continue;
        }
        last = s.frames;
        let bar = "#".repeat(((s.level_db + 70.0).clamp(0.0, 70.0) / 2.0) as usize);
        println!(
            "{:>6.1} dB {:<35} vad {:.2} speaker {:>9} {}",
            s.level_db,
            bar,
            s.vad,
            db(s.speaker_db),
            if s.bypassed { "bypass" } else if s.open { "pass" } else { "mute" }
        );
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Sources => platform::sources()?,
        Command::Status => platform::status()?,
        Command::On { target, filter } => platform::on(&target, filter.params(Settings::load().params))?,
        Command::Off { args } => platform::off(&args)?,
        Command::Default => platform::make_default()?,
        Command::Reset => {
            Link::open().context("cannot open the link file")?.request_reset();
            println!("speaker forgotten; the next voice in the headset is learned anew");
        }
        Command::Monitor => monitor()?,
        #[cfg(windows)]
        Command::Diagnose { print } => platform::diagnose(print)?,
        Command::Process { input, output, trace, filter } => offline::process(&input, &output, trace.as_deref(), filter.params(Settings::load().params))?,
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    #[cfg(windows)]
    if let Some(report) = cli.report.clone() {
        if let Err(error) = run(cli.command) {
            let _ = std::fs::write(report, format!("{error:#}"));
            std::process::exit(1);
        }
        return Ok(());
    }
    run(cli.command)
}
