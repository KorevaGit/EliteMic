//! `elitemic-updater` - without arguments: one tick (run by `elitemic-updater.service`).
//! Release tools (what `releasekit` is for EliteSIP and EliteRec):
//!   elitemic-updater keygen DIR                 new key pair: DIR/releases.key (0600), DIR/releases.pub
//!   elitemic-updater public KEY                 public half of a key file
//!   elitemic-updater hash FILE                  sha256 of a package
//!   elitemic-updater sign MANIFEST KEY OUT      envelope around a payload
//!   elitemic-updater verify ENVELOPE PUB URL    the updater's own check of a signed manifest

mod channel;
mod manifest;
mod run;
#[cfg(unix)]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;

use std::fs;
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use elitemic_host::update;

const MONTHS: [&str; 12] = ["янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"];

#[cfg(unix)]
fn provisioning_path() -> PathBuf {
    PathBuf::from("/usr/lib/elitemic/provisioning.json")
}

#[cfg(unix)]
fn state_dir() -> Result<PathBuf> {
    let dir = PathBuf::from("/var/lib/elitemic/updater");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Next to the exe in Program Files; the installer leaves it readable by SYSTEM and
/// administrators only (it holds the channel's Basic pair).
#[cfg(windows)]
fn provisioning_path() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("provisioning.json"))).unwrap_or_default()
}

/// Downloads wait here before SYSTEM runs them, so users must not be able to write:
/// `%ProgramData%\EliteMicUpdater`, inheritance cut, SYSTEM and administrators only.
#[cfg(windows)]
fn state_dir() -> Result<PathBuf> {
    use std::os::windows::process::CommandExt;
    let dir = PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into())).join("EliteMicUpdater");
    fs::create_dir_all(&dir)?;
    let ok = std::process::Command::new("icacls")
        .arg(&dir)
        .args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"])
        .creation_flags(0x0800_0000)
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        bail!("права на {} не выставились", dir.display());
    }
    Ok(dir)
}

/// UTC: the time of day is only a hint in the status line.
#[cfg(windows)]
fn now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{day} {} {:02}:{:02} UTC", MONTHS[(month - 1) as usize], rest / 3600, rest % 3600 / 60)
}

#[cfg(unix)]
fn now() -> String {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    unsafe { libc::localtime_r(&t, &mut tm) };
    format!("{} {} {:02}:{:02}", tm.tm_mday, MONTHS[tm.tm_mon.clamp(0, 11) as usize], tm.tm_hour, tm.tm_min)
}

fn tick() -> Result<()> {
    // The request marker has done its job (it woke the service through the .path unit).
    let _ = fs::remove_file(update::shared_dir().join(update::REQUEST));
    #[cfg(windows)]
    let _ = fs::create_dir_all(update::shared_dir());
    let provisioning = match run::Provisioning::read(&provisioning_path()) {
        Ok(p) => p,
        Err(error) => {
            update::write_status(&format!("{} — нет настройки канала: {error:#}", now()));
            return Err(error);
        }
    };
    let state = state_dir()?;
    let channel = channel::Https::new(&provisioning.user, &provisioning.password);
    let mut last = String::new();
    let outcome = run::Tick {
        provisioning: &provisioning,
        machine: &system::System,
        channel: &channel,
        state_dir: state,
        log: &mut |line| {
            eprintln!("{line}");
            last = line.lines().next().unwrap_or_default().to_string();
        },
    }
    .run();
    update::write_status(&format!("{} — {last}", now()));
    if outcome == run::Outcome::Failed {
        bail!("{last}");
    }
    Ok(())
}

fn read(path: &str) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| path.to_string())
}

fn tool(args: &[String]) -> Result<()> {
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        #[cfg(unix)]
        ["keygen", dir] => {
            let mut seed = [0u8; 32];
            fs::File::open("/dev/urandom")?.read_exact(&mut seed)?;
            let key = ed25519_dalek::SigningKey::from_bytes(&seed);
            use base64::Engine;
            let dir = Path::new(dir);
            fs::create_dir_all(dir)?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            let path = dir.join("releases.key");
            let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).with_context(|| format!("{} уже есть", path.display()))?;
            std::io::Write::write_all(&mut file, base64::engine::general_purpose::STANDARD.encode(seed).as_bytes())?;
            fs::write(dir.join("releases.pub"), manifest::public_of(&key))?;
            println!("{}", manifest::public_of(&key));
        }
        ["public", key] => println!("{}", manifest::public_of(&manifest::signing_key(&String::from_utf8(read(key)?)?)?)),
        ["hash", file] => println!("{}", run::sha256_file(Path::new(file)).context("файл не читается")?.0),
        ["sign", payload, key, out] => {
            let key = manifest::signing_key(&String::from_utf8(read(key)?)?)?;
            fs::write(out, manifest::sign(&read(payload)?, &key))?;
        }
        ["verify", envelope, public, url] => {
            let key = manifest::public_key(&String::from_utf8(read(public)?)?)?;
            let m = manifest::verified(&read(envelope)?, &key)?;
            if !m.is_served_from(url) {
                bail!("пакет {} не в каталоге EliteMic канала {url}", m.url);
            }
            println!("ок: {} {} {}", m.version_text, m.url, m.sha256);
        }
        _ => bail!("usage: elitemic-updater [keygen DIR | public KEY | hash FILE | sign MANIFEST KEY OUT | verify ENVELOPE PUB URL]"),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = if args.is_empty() { tick() } else { tool(&args) };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("elitemic-updater: {error:#}");
            ExitCode::FAILURE
        }
    }
}
