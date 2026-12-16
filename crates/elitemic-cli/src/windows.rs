use std::path::PathBuf;

use anyhow::{anyhow, bail, Result};
use clap::Args;
use elitemic_dsp::Params;
use elitemic_host::apo_plan::Mode;
use elitemic_host::link::Link;
use elitemic_host::settings::Settings;
use elitemic_host::win::{self, MicState, OnOptions};

#[derive(Args)]
pub struct OnArgs {
    /// Microphone to filter (endpoint id or {guid} from `elitemic sources`); defaults to the
    /// saved one, then to the default microphone
    #[arg(long, conflicts_with = "all")]
    source: Option<String>,
    /// Put the filter on every microphone without vendor effects (installer, SYSTEM task);
    /// microphones that already have it are left alone, Windows audio restarts only when
    /// something changed and nobody records
    #[arg(long)]
    all: bool,
    /// With --all: elitemic_apo.dll was replaced (an update); restart Windows audio to load it,
    /// or as soon as nobody records
    #[arg(long, requires = "all")]
    reload: bool,
    /// Effect slot: lfx (pre-mix, like Equalizer APO) or sfx (stream effect); try sfx if lfx
    /// does not filter on some driver
    #[arg(long, default_value = "lfx", value_parser = parse_mode)]
    mode: Mode,
    /// Also make that microphone the default one
    #[arg(long)]
    default: bool,
    /// Do not restart the audio services (the change applies after a reboot)
    #[arg(long)]
    no_restart: bool,
    /// Path to elitemic_apo.dll [default: next to elitemic.exe]
    #[arg(long)]
    dll: Option<PathBuf>,
}

fn parse_mode(s: &str) -> Result<Mode, String> {
    Mode::parse(s).ok_or_else(|| "expected lfx or sfx".into())
}

#[derive(Args)]
pub struct OffArgs {
    /// Do not restart the audio services
    #[arg(long)]
    no_restart: bool,
    /// Also remove the APO registration (used by the uninstaller)
    #[arg(long)]
    unregister: bool,
}

pub fn sources() -> Result<()> {
    let status = win::status()?;
    for mic in &status.microphones {
        let mut marks = Vec::new();
        if status.default_source.as_deref() == Some(mic.name.as_str()) {
            marks.push("default");
        }
        if status.master.as_deref() == Some(mic.name.as_str()) {
            marks.push("filtered");
        }
        let marks = if marks.is_empty() { String::new() } else { format!("  ({})", marks.join(", ")) };
        println!("{}  [{}]{marks}", mic.name, mic.description);
    }
    Ok(())
}

pub fn status() -> Result<()> {
    let status = win::status()?;
    match &status.dll {
        Some(dll) => println!("apo: {}{}", dll.display(), if dll.is_file() { "" } else { " (missing!)" }),
        None => println!("apo: not registered"),
    }
    let name = |id: &str| status.microphones.iter().find(|m| m.name == id).map_or(id.to_string(), |m| m.description.clone());
    println!("default microphone: {}", status.default_source.as_deref().map(name).unwrap_or_else(|| "none".into()));
    let state = match status.state {
        MicState::On => "on",
        MicState::Off => "off",
        MicState::Inconsistent => "inconsistent (run `elitemic off`, then `elitemic on`)",
    };
    println!("filter: {state}{}", status.master.as_deref().map(|m| format!(", on {}", name(m))).unwrap_or_default());
    for install in &status.installs {
        let loaded = if status.not_loaded.iter().any(|g| g.eq_ignore_ascii_case(&install.guid)) { " — Windows does NOT load it here (see `elitemic diagnose`)" } else { "" };
        println!("  endpoint {} slot {}{loaded}", install.guid, install.slot);
    }
    if status.state == MicState::On && !status.is_default() {
        println!("warning: the filtered microphone is not the default one (`elitemic default`)");
    }
    let busy = win::recording_processes();
    let call = elitemic_host::calls::Calls::open().is_ok_and(|c| c.active());
    println!("EliteSIP call: {}", if call { "on (filter passes the microphone through)" } else { "off" });
    println!("recording now: {}", if busy.is_empty() { "nobody".into() } else { busy.join(", ") });
    crate::print_filter("nobody is recording from the microphone");
    println!("log: {}", elitemic_host::data_dir().join("apo.log").display());
    Ok(())
}

pub fn on(args: &OnArgs, params: Params) -> Result<()> {
    if args.all {
        let report = win::on_all(args.dll.as_deref(), args.mode, !args.no_restart, args.reload)?;
        for name in &report.added {
            println!("filter put on {name}");
        }
        for (name, reason) in &report.skipped {
            println!("skipped {name}: {reason}");
        }
        for note in &report.notes {
            println!("{note}");
        }
        for name in &report.failed {
            println!("Windows does not load the filter on {name} in any slot");
        }
        if report.restarted {
            println!("Windows audio restarted");
        } else if report.pending {
            println!("somebody records: Windows audio restarts on the next run");
        }
        Link::open()?.send_params(&params);
        if args.default {
            if let Some(id) = win::status()?.master {
                win::set_default_microphone(&id)?;
            }
        }
        return Ok(());
    }
    let source = args.source.clone().or(Settings::load().source);
    let options = OnOptions { source: source.as_deref(), dll: args.dll.as_deref(), mode: args.mode, restart: !args.no_restart };
    let id = win::on(&options)?;
    Link::open()?.send_params(&params);
    println!("filter is on {id}{}", if args.no_restart { " (takes effect after a reboot)" } else { "" });
    if args.default {
        win::set_default_microphone(&id)?;
        println!("{id} is the default microphone");
    }
    Ok(())
}

pub fn off(args: &OffArgs) -> Result<()> {
    let count = win::off(!args.no_restart)?;
    if args.unregister {
        win::unregister()?;
    }
    println!("filter removed from {count} microphone(s)");
    Ok(())
}

pub fn diagnose(print: bool) -> Result<()> {
    if print {
        print!("{}", win::report(""));
        return Ok(());
    }
    let path = win::save_report("")?;
    println!("report saved: {}", path.display());
    Ok(())
}

pub fn make_default() -> Result<()> {
    let status = win::status()?;
    let Some(id) = status.master else { bail!("the filter is not on any microphone") };
    win::set_default_microphone(&id).map_err(|e| anyhow!("{e:#}"))?;
    println!("{id} is the default microphone");
    Ok(())
}
