//! Start the tray at login. Linux: the package installs `/etc/xdg/autostart/elitemic-autostart.desktop`;
//! switching it off writes a same-named file with `Hidden=true` to `~/.config/autostart`, which
//! overrides it for this user (XDG autostart spec). Windows: `HKCU\...\Run\EliteMic`.

use std::env;
use std::io;
#[cfg(unix)]
use std::path::PathBuf;

/// Argument that starts the tray instead of the window.
pub const TRAY_ARG: &str = "--tray";

#[cfg(unix)]
pub const FILE: &str = "elitemic-autostart.desktop";

#[cfg(unix)]
fn user_file() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("autostart")
        .join(FILE)
}

#[cfg(unix)]
fn system_file() -> PathBuf {
    PathBuf::from("/etc/xdg/autostart").join(FILE)
}

/// Whether a desktop entry starts anything: `Hidden=true` deletes it, GNOME and Cinnamon
/// also honour `X-GNOME-Autostart-enabled=false`.
pub fn entry_enabled(text: &str) -> bool {
    !text.lines().filter_map(|l| l.split_once('=')).any(|(k, v)| {
        let (k, v) = (k.trim(), v.trim());
        (k == "Hidden" && v == "true") || (k == "X-GNOME-Autostart-enabled" && v == "false")
    })
}

fn quote(exec: &str) -> String {
    if exec.contains(|c: char| c.is_whitespace() || "\"'\\$`".contains(c)) {
        format!("\"{}\"", exec.replace('\\', "\\\\").replace('"', "\\\"").replace('`', "\\`").replace('$', "\\$"))
    } else {
        exec.to_string()
    }
}

pub fn entry(exec: &str, on: bool) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=EliteMic\nComment=Шумоподавление микрофона в трее\nExec={} {TRAY_ARG}\nIcon=elitemic\nTerminal=false\nNoDisplay=true\nHidden={}\nX-GNOME-Autostart-enabled={on}\n",
        quote(exec),
        !on
    )
}

#[cfg(unix)]
pub fn is_enabled() -> bool {
    match std::fs::read_to_string(user_file()) {
        Ok(text) => entry_enabled(&text),
        Err(_) => std::fs::read_to_string(system_file()).is_ok_and(|t| entry_enabled(&t)),
    }
}

#[cfg(unix)]
pub fn set_enabled(on: bool) -> io::Result<()> {
    let path = user_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let exe = env::current_exe()?;
    std::fs::write(path, entry(&exe.to_string_lossy(), on))
}

#[cfg(windows)]
const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
fn reg(args: &[&str]) -> io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg").args(args).creation_flags(0x0800_0000).output()
}

#[cfg(windows)]
pub fn is_enabled() -> bool {
    reg(&["query", RUN, "/v", "EliteMic"]).is_ok_and(|o| o.status.success())
}

#[cfg(windows)]
pub fn set_enabled(on: bool) -> io::Result<()> {
    let out = if on {
        let exe = env::current_exe()?;
        reg(&["add", RUN, "/v", "EliteMic", "/t", "REG_SZ", "/d", &format!("\"{}\" {TRAY_ARG}", exe.display()), "/f"])?
    } else {
        reg(&["delete", RUN, "/v", "EliteMic", "/f"])?
    };
    if out.status.success() || (!on && !is_enabled()) {
        Ok(())
    } else {
        Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_entries_are_off() {
        assert!(entry_enabled("[Desktop Entry]\nExec=elitemic-gui --tray\n"));
        assert!(!entry_enabled("[Desktop Entry]\nHidden=true\n"));
        assert!(!entry_enabled("[Desktop Entry]\nX-GNOME-Autostart-enabled=false\n"));
        assert!(entry_enabled(&entry("/usr/bin/elitemic-gui", true)));
        assert!(!entry_enabled(&entry("/usr/bin/elitemic-gui", false)));
    }

    #[test]
    fn quotes_paths_with_spaces() {
        assert!(entry("/usr/bin/elitemic-gui", true).contains("Exec=/usr/bin/elitemic-gui --tray\n"));
        assert!(entry("/home/a b/elitemic-gui", true).contains("Exec=\"/home/a b/elitemic-gui\" --tray\n"));
    }
}
