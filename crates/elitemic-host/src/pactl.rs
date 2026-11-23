use std::process::Command;

use anyhow::{bail, Context, Result};

pub fn run(args: &[&str]) -> Result<String> {
    let output = Command::new("pactl")
        .args(args)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .output()
        .context("failed to run pactl (install pulseaudio-utils)")?;
    if !output.status.success() {
        bail!("pactl {} failed: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub name: String,
    pub version: String,
    pub default_source: String,
}

impl Server {
    pub fn is_pipewire(&self) -> bool {
        self.name.contains("PipeWire")
    }
}

fn field(info: &str, key: &str) -> String {
    info.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

pub fn parse_server(info: &str) -> Server {
    Server {
        name: field(info, "Server Name"),
        version: field(info, "Server Version"),
        default_source: field(info, "Default Source"),
    }
}

pub fn server() -> Result<Server> {
    Ok(parse_server(&run(&["info"])?))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub index: u32,
    pub name: String,
    pub args: String,
}

pub fn parse_modules(list: &str) -> Vec<Module> {
    list.lines()
        .filter_map(|line| {
            let mut columns = line.split('\t');
            Some(Module {
                index: columns.next()?.trim().parse().ok()?,
                name: columns.next()?.to_string(),
                args: columns.next().unwrap_or_default().to_string(),
            })
        })
        .collect()
}

pub fn modules() -> Result<Vec<Module>> {
    Ok(parse_modules(&run(&["list", "short", "modules"])?))
}

pub fn parse_sources(list: &str) -> Vec<String> {
    list.lines().filter_map(|line| line.split('\t').nth(1)).map(str::to_string).collect()
}

pub fn sources() -> Result<Vec<String>> {
    Ok(parse_sources(&run(&["list", "short", "sources"])?))
}

/// `(name, description)` of every source, from the long `pactl list sources` output.
pub fn parse_source_descriptions(list: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in list.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("Name: ") {
            out.push((name.to_string(), name.to_string()));
        } else if let (Some(description), Some(last)) = (line.strip_prefix("Description: "), out.last_mut()) {
            last.1 = description.to_string();
        }
    }
    out
}

pub fn source_descriptions() -> Result<Vec<(String, String)>> {
    Ok(parse_source_descriptions(&run(&["list", "sources"])?))
}

pub fn load_module(name: &str, args: &str) -> Result<u32> {
    let mut command = vec!["load-module", name];
    command.extend(args.split_whitespace());
    let output = run(&command)?;
    output.trim().parse().with_context(|| format!("unexpected pactl output for {name}: {output:?}"))
}

pub fn unload_module(index: u32) -> Result<()> {
    run(&["unload-module", &index.to_string()]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pulseaudio_info() {
        let info = "Server String: /run/user/1000/pulse/native\nServer Name: pulseaudio\nServer Version: 13.99.1\nDefault Sink: auto_null\nDefault Source: alsa_input.usb-headset.mono-fallback\n";
        let server = parse_server(info);
        assert!(!server.is_pipewire());
        assert_eq!(server.version, "13.99.1");
        assert_eq!(server.default_source, "alsa_input.usb-headset.mono-fallback");
    }

    #[test]
    fn parses_pipewire_info() {
        let server = parse_server("Server Name: PulseAudio (on PipeWire 1.0.5)\nServer Version: 15.0.0\n");
        assert!(server.is_pipewire());
        assert_eq!(server.default_source, "");
    }

    #[test]
    fn parses_modules_with_and_without_arguments() {
        let list = "7\tmodule-null-sink\tsink_name=elitemic_out rate=48000\t\n8\tmodule-always-sink\t\t\n";
        assert_eq!(
            parse_modules(list),
            vec![
                Module { index: 7, name: "module-null-sink".into(), args: "sink_name=elitemic_out rate=48000".into() },
                Module { index: 8, name: "module-always-sink".into(), args: String::new() },
            ]
        );
    }

    #[test]
    fn parses_source_descriptions() {
        let list = "Source #0\n\tState: SUSPENDED\n\tName: alsa_output.pci.analog-stereo.monitor\n\tDescription: Monitor of Built-in Audio\n\tDriver: module-alsa-card.c\n\tProperties:\n\t\tdevice.description = \"Built-in\"\nSource #1\n\tName: alsa_input.usb-Logitech_H390-00.mono-fallback\n\tDescription: Logitech USB Headset Mono\n";
        assert_eq!(
            parse_source_descriptions(list),
            vec![
                ("alsa_output.pci.analog-stereo.monitor".into(), "Monitor of Built-in Audio".into()),
                ("alsa_input.usb-Logitech_H390-00.mono-fallback".into(), "Logitech USB Headset Mono".into()),
            ]
        );
    }

    #[test]
    fn parses_source_names() {
        let list = "0\tauto_null.monitor\tmodule-null-sink.c\ts16le 2ch 44100Hz\tSUSPENDED\n1\tmic\tmodule-alsa-card.c\ts16le 1ch 48000Hz\tIDLE\n";
        assert_eq!(parse_sources(list), vec!["auto_null.monitor", "mic"]);
    }
}
