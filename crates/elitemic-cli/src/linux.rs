use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use clap::Args;
use elitemic_dsp::Params;
use elitemic_host::settings::Settings;
use elitemic_host::virtual_mic::{self, MicState, OnOptions, SOURCE};

#[derive(Args)]
pub struct OnArgs {
    /// Microphone to filter; defaults to the saved one, then to the system default source
    #[arg(long)]
    source: Option<String>,
    /// Path to libelitemic_ladspa.so
    #[arg(long)]
    plugin: Option<PathBuf>,
    /// Make the virtual microphone the system default source
    #[arg(long)]
    default: bool,
    /// Wait up to this many seconds for the sound server (useful at login)
    #[arg(long, default_value_t = 0)]
    wait: u64,
}

#[derive(Args)]
pub struct OffArgs {}

pub fn sources() -> Result<()> {
    let status = virtual_mic::status()?;
    for mic in &status.microphones {
        let default = if mic.name == status.server.default_source { "  (default)" } else { "" };
        println!("{}  [{}]{default}", mic.name, mic.description);
    }
    Ok(())
}

pub fn status() -> Result<()> {
    let status = virtual_mic::status()?;
    println!("server: {} {} ({})", status.server.name, status.server.version, status.backend());
    println!("default source: {}", status.server.default_source);
    let state = match status.state {
        MicState::On => "on",
        MicState::Off => "off",
        MicState::Inconsistent => "inconsistent (run `elitemic off`)",
    };
    println!("virtual microphone: {state}{}", status.master.map(|m| format!(", filtering {m}")).unwrap_or_default());
    for module in &status.modules {
        println!("  module {} {} {}", module.index, module.name, module.args);
    }
    crate::print_filter(&format!("nobody is recording from {SOURCE}"));
    Ok(())
}

pub fn on(args: &OnArgs, params: Params) -> Result<()> {
    if args.wait > 0 {
        virtual_mic::wait_for_server(Duration::from_secs(args.wait))?;
    }
    let source = args.source.clone().or(Settings::load().source);
    let master = virtual_mic::on(&OnOptions { source: source.as_deref(), plugin: args.plugin.as_deref(), params })?;
    println!("{SOURCE} is on, filtering {master}");
    if args.default {
        match virtual_mic::set_default() {
            Ok(()) => println!("{SOURCE} is the default source"),
            Err(error) => eprintln!("warning: could not make {SOURCE} the default source: {error:#}"),
        }
    }
    Ok(())
}

pub fn off(_: &OffArgs) -> Result<()> {
    match virtual_mic::off()? {
        0 => println!("{SOURCE} was not loaded"),
        count => println!("{SOURCE} is off ({count} modules unloaded)"),
    }
    Ok(())
}

pub fn make_default() -> Result<()> {
    virtual_mic::set_default()?;
    println!("{SOURCE} is the default source");
    Ok(())
}
