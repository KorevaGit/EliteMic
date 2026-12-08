//! Between the window and the updater service (`elitemic-updater`, root, run by systemd), as in
//! EliteRec: the window drops `update-requested` into the shared directory to wake the service
//! (`elitemic-updater.path`), the service leaves its last answer in `status`.
//! The directory exists only when EliteMic runs from the package.
//!
//! Windows: the updater is the SYSTEM task `EliteMic\Update`; the window starts it with
//! `schtasks /Run` (users may run it) instead of dropping the marker, and the status line lives
//! in `%ProgramData%\EliteMic\updates`.

use std::fs;
#[cfg(unix)]
use std::fs::OpenOptions;
#[cfg(unix)]
use std::io;
use std::io::Write;
use std::path::PathBuf;
use std::time::SystemTime;

pub const REQUEST: &str = "update-requested";
pub const STATUS: &str = "status";

#[cfg(unix)]
pub fn shared_dir() -> PathBuf {
    PathBuf::from("/var/lib/elitemic/updates")
}

#[cfg(windows)]
pub fn shared_dir() -> PathBuf {
    crate::data_dir().join("updates")
}

/// Channel layout on the EliteSIP update server (`elitesip_update`), next to EliteSIP and EliteRec.
#[cfg(unix)]
pub const CHANNEL_DIR: &str = "releases/elitemic/linux";
#[cfg(windows)]
pub const CHANNEL_DIR: &str = "releases/elitemic/windows";

pub fn manifest_key() -> String {
    format!("{CHANNEL_DIR}/current.json")
}

#[cfg(unix)]
pub fn package_name(version: &str) -> String {
    format!("EliteMic-{version}.deb")
}

#[cfg(windows)]
pub fn package_name(version: &str) -> String {
    format!("EliteMic-{version}-setup.exe")
}

pub fn package_key(version: &str) -> String {
    format!("{CHANNEL_DIR}/{}", package_name(version))
}

fn shared(name: &str) -> PathBuf {
    shared_dir().join(name)
}

pub fn is_available() -> bool {
    shared_dir().is_dir()
}

/// The SYSTEM task that updates EliteMic on Windows; users may start it.
#[cfg(windows)]
pub const UPDATE_TASK: &str = r"EliteMic\Update";

/// Asks the updater to look at the channel now. False when not installed from the installer.
#[cfg(windows)]
pub fn request_check() -> bool {
    use std::os::windows::process::CommandExt;
    is_available()
        && std::process::Command::new("schtasks").args(["/Run", "/TN", UPDATE_TASK]).creation_flags(0x0800_0000).status().is_ok_and(|s| s.success())
}

/// Asks the service to look at the channel now. False when not installed from the package.
#[cfg(unix)]
pub fn request_check() -> bool {
    if !is_available() {
        return false;
    }
    // Touching an existing marker someone else created must not need O_CREAT on their file.
    let path = shared(REQUEST);
    if OpenOptions::new().write(true).truncate(true).open(&path).is_ok() {
        return true;
    }
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(_) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o666));
            }
            true
        }
        Err(error) => error.kind() == io::ErrorKind::AlreadyExists,
    }
}

/// The service's last answer and when it was written.
pub fn status() -> Option<(String, SystemTime)> {
    let path = shared(STATUS);
    let text = fs::read_to_string(&path).ok()?;
    let at = fs::metadata(&path).and_then(|m| m.modified()).ok()?;
    Some((text.trim_end().to_string(), at))
}

/// Service side. Errors are ignored: the status line must never stop an update.
pub fn write_status(line: &str) {
    if !is_available() {
        return;
    }
    let path = shared(STATUS);
    let tmp = shared("status.tmp");
    let written = fs::File::create(&tmp).and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
    if written.is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644));
        }
        let _ = fs::rename(tmp, path);
    }
}

/// `1.2.3` from a Debian version such as `1.2.3-1` or `1.2.3+git`.
pub fn parse_version(text: &str) -> Option<[u32; 3]> {
    let core = text.trim().split(['-', '+', '~']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u32>().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("0.1.0"), Some([0, 1, 0]));
        assert_eq!(parse_version("1.10.2-1"), Some([1, 10, 2]));
        assert!(parse_version("1.2.3").unwrap() < parse_version("1.10.0").unwrap());
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("x.2.3"), None);
    }

    #[test]
    fn channel_layout() {
        #[cfg(unix)]
        assert_eq!(package_key("0.2.0"), "releases/elitemic/linux/EliteMic-0.2.0.deb");
        #[cfg(windows)]
        assert_eq!(package_key("0.2.0"), "releases/elitemic/windows/EliteMic-0.2.0-setup.exe");
        assert_eq!(manifest_key(), format!("{CHANNEL_DIR}/current.json"));
    }
}
