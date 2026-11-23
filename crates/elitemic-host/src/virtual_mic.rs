use std::env;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use elitemic_dsp::Params;

use crate::ladspa_controls;
use crate::pactl::{self, Module, Server};

pub const SOURCE: &str = "elitemic_mic";
const FILTER_SINK: &str = "elitemic_in";
const OUTPUT_SINK: &str = "elitemic_out";
const LABEL: &str = "elitemic_mono";
pub const PLUGIN_FILE: &str = "libelitemic_ladspa.so";

fn is_ours(module: &Module) -> bool {
    [SOURCE, FILTER_SINK, OUTPUT_SINK].iter().any(|name| module.args.contains(name))
}

pub fn is_microphone(source: &str) -> bool {
    !source.ends_with(".monitor") && !source.starts_with("elitemic_")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicState {
    On,
    Off,
    Inconsistent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Microphone {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub server: Server,
    pub state: MicState,
    pub modules: Vec<Module>,
    pub microphones: Vec<Microphone>,
    /// The microphone the virtual one is fed from, when it is on.
    pub master: Option<String>,
}

impl Status {
    pub fn backend(&self) -> &'static str {
        if self.server.is_pipewire() {
            "pipewire"
        } else {
            "pulseaudio"
        }
    }

    pub fn is_default(&self) -> bool {
        self.server.default_source == SOURCE
    }
}

fn arg<'a>(args: &'a str, key: &str) -> Option<&'a str> {
    args.split_whitespace().find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
}

fn master_of(modules: &[Module]) -> Option<String> {
    modules.iter().find_map(|m| match m.name.as_str() {
        "module-ladspa-source" => arg(&m.args, "master"),
        "module-loopback" => arg(&m.args, "source"),
        _ => None,
    })
    .map(str::to_string)
}

pub fn status() -> Result<Status> {
    let server = pactl::server()?;
    let modules: Vec<Module> = pactl::modules()?.into_iter().filter(is_ours).collect();
    let sources = pactl::source_descriptions()?;
    let present = sources.iter().any(|(name, _)| name == SOURCE);
    let state = match (present, modules.is_empty()) {
        (true, false) => MicState::On,
        (false, true) => MicState::Off,
        _ => MicState::Inconsistent,
    };
    Ok(Status {
        server,
        state,
        master: master_of(&modules),
        modules,
        microphones: sources
            .into_iter()
            .filter(|(name, _)| is_microphone(name))
            .map(|(name, description)| Microphone { name, description })
            .collect(),
    })
}

/// Waits until the sound server answers; used at login, when it may still be starting.
pub fn wait_for_server(timeout: Duration) -> Result<Server> {
    let deadline = Instant::now() + timeout;
    loop {
        match pactl::server() {
            Ok(server) => return Ok(server),
            Err(error) if Instant::now() >= deadline => return Err(error),
            Err(_) => thread::sleep(Duration::from_millis(500)),
        }
    }
}

pub fn find_plugin(explicit: Option<&Path>) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    match explicit {
        Some(path) => candidates.push(path.to_path_buf()),
        None => {
            if let Some(path) = env::var_os("ELITEMIC_PLUGIN") {
                candidates.push(PathBuf::from(path));
            }
            if let Some(dir) = env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
                candidates.push(dir.join(PLUGIN_FILE));
                candidates.push(dir.join("../lib/ladspa").join(PLUGIN_FILE));
            }
            candidates.push(Path::new("/usr/lib/ladspa").join(PLUGIN_FILE));
            candidates.push(Path::new("/usr/local/lib/ladspa").join(PLUGIN_FILE));
            if let Some(home) = env::var_os("HOME") {
                candidates.push(Path::new(&home).join(".ladspa").join(PLUGIN_FILE));
            }
        }
    }
    candidates
        .iter()
        .find_map(|path| path.canonicalize().ok())
        .ok_or_else(|| anyhow!("{PLUGIN_FILE} not found (looked in {candidates:?})"))
}

fn pick_source(server: &Server, requested: Option<&str>) -> Result<String> {
    let sources = pactl::sources()?;
    if let Some(source) = requested {
        if sources.iter().any(|s| s == source) {
            return Ok(source.to_string());
        }
    }
    if is_microphone(&server.default_source) && sources.contains(&server.default_source) {
        return Ok(server.default_source.clone());
    }
    sources.into_iter().find(|s| is_microphone(s)).ok_or_else(|| anyhow!("no microphone found"))
}

fn load_all(steps: &[(&str, String)]) -> Result<()> {
    let mut loaded = Vec::new();
    for (module, args) in steps {
        match pactl::load_module(module, args) {
            Ok(index) => loaded.push(index),
            Err(error) => {
                for index in loaded.into_iter().rev() {
                    let _ = pactl::unload_module(index);
                }
                return Err(error.context(format!("could not load {module}")));
            }
        }
    }
    Ok(())
}

pub fn off() -> Result<usize> {
    let modules: Vec<Module> = pactl::modules()?.into_iter().filter(is_ours).collect();
    for module in modules.iter().rev() {
        pactl::unload_module(module.index).with_context(|| format!("could not unload {}", module.name))?;
    }
    Ok(modules.len())
}

pub struct OnOptions<'a> {
    /// Preferred microphone; falls back to the default source when it is gone.
    pub source: Option<&'a str>,
    pub plugin: Option<&'a Path>,
    pub params: Params,
}

/// Creates the virtual microphone, replacing an existing one, and returns the microphone it
/// filters. Making it the default is a separate step (`set_default`): it needs the session
/// manager, and a failure there must not tear down a working microphone.
pub fn on(options: &OnOptions) -> Result<String> {
    let server = pactl::server()?;
    let plugin = find_plugin(options.plugin)?;
    let plugin = plugin.to_str().filter(|p| !p.contains(char::is_whitespace)).ok_or_else(|| anyhow!("plugin path {plugin:?} must not contain spaces"))?;
    off()?;
    let source = pick_source(&pactl::server()?, options.source)?;
    let controls = ladspa_controls(&options.params).map(|v| v.to_string()).join(",");
    let filter = format!("label={LABEL} plugin={plugin} control={controls}");
    let steps = if server.is_pipewire() {
        vec![(
            "module-ladspa-source",
            format!("source_name={SOURCE} master={source} rate=48000 channels=1 {filter} source_properties=device.description=EliteMic"),
        )]
    } else {
        vec![
            ("module-null-sink", format!("sink_name={OUTPUT_SINK} rate=48000 channels=1 sink_properties=device.description=EliteMic-output")),
            ("module-ladspa-sink", format!("sink_name={FILTER_SINK} sink_master={OUTPUT_SINK} {filter} sink_properties=device.description=EliteMic-filter")),
            ("module-loopback", format!("source={source} sink={FILTER_SINK} channels=1 latency_msec=30 source_dont_move=true sink_dont_move=true")),
            ("module-remap-source", format!("master={OUTPUT_SINK}.monitor source_name={SOURCE} channels=1 source_properties=device.description=EliteMic")),
        ]
    };
    load_all(&steps)?;
    Ok(source)
}

pub fn set_default() -> Result<()> {
    if !pactl::sources()?.iter().any(|s| s == SOURCE) {
        bail!("{SOURCE} is not loaded");
    }
    pactl::run(&["set-default-source", SOURCE]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(name: &str, args: &str) -> Module {
        Module { index: 1, name: name.into(), args: args.into() }
    }

    #[test]
    fn finds_master_on_both_backends() {
        let pipewire = [module("module-ladspa-source", "source_name=elitemic_mic master=alsa_input.usb-headset rate=48000")];
        assert_eq!(master_of(&pipewire).as_deref(), Some("alsa_input.usb-headset"));
        let pulse = [
            module("module-null-sink", "sink_name=elitemic_out rate=48000"),
            module("module-loopback", "source=alsa_input.pci-0000_00_1b.0.analog-stereo sink=elitemic_in channels=1"),
        ];
        assert_eq!(master_of(&pulse).as_deref(), Some("alsa_input.pci-0000_00_1b.0.analog-stereo"));
        assert_eq!(master_of(&[]), None);
    }

    #[test]
    fn microphones_exclude_monitors_and_our_own_source() {
        assert!(is_microphone("alsa_input.usb-headset.mono-fallback"));
        assert!(!is_microphone("alsa_output.pci.analog-stereo.monitor"));
        assert!(!is_microphone(SOURCE));
    }

    #[test]
    fn recognises_our_modules_only() {
        assert!(is_ours(&module("module-remap-source", "master=elitemic_out.monitor source_name=elitemic_mic")));
        assert!(!is_ours(&module("module-loopback", "source=mic sink=speakers")));
    }
}
