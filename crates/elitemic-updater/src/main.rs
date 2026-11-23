//! `elitemic-updater` - without arguments: one tick (run by `elitemic-updater.service`).
//! Release tools (what `releasekit` is for EliteSIP and EliteRec):
//!   elitemic-updater keygen DIR                 new key pair: DIR/releases.key (0600), DIR/releases.pub
//!   elitemic-updater public KEY                 public half of a key file
//!   elitemic-updater hash FILE                  sha256 of a package
//!   elitemic-updater sign MANIFEST KEY OUT      envelope around a payload
//!   elitemic-updater verify ENVELOPE PUB URL    the updater's own check of a signed manifest

mod manifest;
mod run;
mod system;

use std::fs;
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use elitemic_host::update;

const PROVISIONING: &str = "/usr/lib/elitemic/provisioning.json";
const STATE: &str = "/var/lib/elitemic/updater";

fn now() -> String {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    unsafe { libc::localtime_r(&t, &mut tm) };
    const MONTHS: [&str; 12] = ["янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"];
    format!("{} {} {:02}:{:02}", tm.tm_mday, MONTHS[tm.tm_mon.clamp(0, 11) as usize], tm.tm_hour, tm.tm_min)
}

fn tick() -> Result<()> {
    // The request marker has done its job (it woke the service through the .path unit).
    let _ = fs::remove_file(Path::new(update::SHARED_DIR).join(update::REQUEST));
    let provisioning = match run::Provisioning::read(Path::new(PROVISIONING)) {
        Ok(p) => p,
        Err(error) => {
            update::write_status(&format!("{} — нет настройки канала: {error:#}", now()));
            return Err(error);
        }
    };
    fs::create_dir_all(STATE)?;
    let channel = system::Https::new(&provisioning.user, &provisioning.password);
    let mut last = String::new();
    let outcome = run::Tick {
        provisioning: &provisioning,
        machine: &system::System,
        channel: &channel,
        state_dir: PathBuf::from(STATE),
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
