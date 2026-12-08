//! One tick of the updater (service `elitemic-updater`, timer every 4 h and on request), in the
//! order of EliteRec's `UpdaterRun`: manifest and its signature -> package and its hash ->
//! close EliteMic -> install -> start the tray again (after a failed install too: the old version
//! is still there).
//!
//! Unlike EliteRec nothing has to wait for a recording: the filter lives in the sound server and
//! keeps its loaded plugin; the new one is used from the next login or microphone switch.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use ed25519_dalek::VerifyingKey;
use elitemic_host::update::{manifest_key, package_name};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::manifest::{self, Manifest};

pub const MAX_MANIFEST: u64 = 64 * 1024;
pub const MAX_PACKAGE: u64 = 256 * 1024 * 1024;

/// The package's factory settings (`/usr/lib/elitemic/provisioning.json`, root only): channel,
/// Basic pair (shared with EliteSIP and EliteRec), EliteMic's public release key.
pub struct Provisioning {
    pub base_url: String,
    pub user: String,
    pub password: String,
    pub key: VerifyingKey,
}

#[derive(Deserialize)]
struct ProvisioningFile {
    updates: Updates,
    #[serde(rename = "releasesPublicKey")]
    releases_public_key: String,
}

#[derive(Deserialize)]
struct Updates {
    #[serde(rename = "baseURL")]
    base_url: String,
    user: String,
    password: String,
}

impl Provisioning {
    pub fn read(path: &Path) -> Result<Self> {
        let file: ProvisioningFile = serde_json::from_slice(&fs::read(path).with_context(|| format!("{}", path.display()))?)?;
        Ok(Self {
            base_url: file.updates.base_url.trim_end_matches('/').to_string(),
            user: file.updates.user,
            password: file.updates.password,
            key: manifest::public_key(&file.releases_public_key)?,
        })
    }

    pub fn manifest_url(&self) -> String {
        format!("{}/{}", self.base_url, manifest_key())
    }
}

/// A running EliteMic (window, tray or menu) and what it takes to start the tray again in that
/// user's graphical session.
#[derive(Clone, Debug, PartialEq)]
pub struct RunningApp {
    pub pid: u32,
    pub user: String,
    pub session: Vec<(String, String)>,
}

/// What a tick asks the system for (a trait, so the order is tested without root).
pub trait Machine {
    fn installed_version(&self) -> Option<[u32; 3]>;
    fn running_apps(&self) -> Vec<RunningApp>;
    fn stop(&self, apps: &[RunningApp]);
    fn install(&self, package: &Path) -> (bool, String);
    fn relaunch(&self, apps: &[RunningApp]);
}

pub trait Channel {
    /// `Ok(None)` on 404.
    fn get(&self, url: &str, limit: u64) -> Result<Option<Vec<u8>>>;
    fn download(&self, url: &str, to: &Path, limit: u64) -> Result<()>;
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    UpToDate,
    Installed,
    Failed,
}

fn text(v: [u32; 3]) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

pub struct Tick<'a> {
    pub provisioning: &'a Provisioning,
    pub machine: &'a dyn Machine,
    pub channel: &'a dyn Channel,
    pub state_dir: PathBuf,
    pub log: &'a mut dyn FnMut(&str),
}

impl Tick<'_> {
    pub fn run(&mut self) -> Outcome {
        let Some(installed) = self.machine.installed_version() else {
            (self.log)("установленная версия не читается — такт пропущен");
            return Outcome::Failed;
        };
        let manifest_url = self.provisioning.manifest_url();
        let manifest = match self.channel.get(&manifest_url, MAX_MANIFEST).and_then(|data| match data {
            None => Ok(None),
            Some(data) => manifest::verified(&data, &self.provisioning.key).map(Some),
        }) {
            Ok(Some(m)) => m,
            Ok(None) => {
                (self.log)("на канале нет выпуска EliteMic");
                return Outcome::UpToDate;
            }
            Err(error) => {
                (self.log)(&format!("манифест отклонён: {error:#}"));
                return Outcome::Failed;
            }
        };
        if !manifest.is_served_from(&manifest_url) {
            (self.log)(&format!("пакет {} не в каталоге EliteMic этого канала — отклонён", manifest.url));
            return Outcome::Failed;
        }
        // Strictly newer: the same version is this build, an older one is a rollback for a person.
        if manifest.version <= installed {
            (self.log)(&format!("актуально: {}", text(installed)));
            return Outcome::UpToDate;
        }
        let package = self.state_dir.join(package_name(&manifest.version_text));
        if let Err(error) = self.ensure_package(&manifest, &package) {
            (self.log)(&format!("{error:#}"));
            return Outcome::Failed;
        }
        let apps = self.machine.running_apps();
        if !apps.is_empty() {
            let mut users: Vec<_> = apps.iter().map(|a| a.user.as_str()).collect();
            users.dedup();
            (self.log)(&format!("закрываю EliteMic: {}", users.join(", ")));
            self.machine.stop(&apps);
        }
        let (mut ok, output) = self.machine.install(&package);
        // apt can succeed without changing anything (a mislabelled package): trust dpkg, not the exit code.
        ok &= self.machine.installed_version() == Some(manifest.version);
        (self.log)(&format!("{} {}\n{}", if ok { "поставлено" } else { "установка не удалась" }, manifest.version_text, output.trim()));
        if !apps.is_empty() {
            self.machine.relaunch(&apps);
        }
        if ok {
            self.prune(&package);
            Outcome::Installed
        } else {
            Outcome::Failed
        }
    }

    fn ensure_package(&self, manifest: &Manifest, package: &Path) -> Result<()> {
        if package.exists() && matches(package, manifest) {
            return Ok(());
        }
        let part = package.with_file_name(format!("{}.part", package.file_name().unwrap_or_default().to_string_lossy()));
        let limit = if manifest.size > 0 { manifest.size } else { MAX_PACKAGE };
        let result = self.channel.download(&manifest.url, &part, limit.min(MAX_PACKAGE)).context("пакет не скачался").and_then(|()| {
            // Only what is signed is installed: the hash comes from the signed manifest.
            if matches(&part, manifest) {
                fs::rename(&part, package).context("пакет не сохранился")
            } else {
                Err(anyhow!("отпечаток пакета не совпал с манифестом — отклонён"))
            }
        });
        let _ = fs::remove_file(&part);
        result
    }

    fn prune(&self, keep: &Path) {
        for entry in fs::read_dir(&self.state_dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path != keep && path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("EliteMic-")) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

pub fn sha256_file(path: &Path) -> Option<(String, u64)> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&buffer[..read]);
    }
    Some((hasher.finalize().iter().map(|b| format!("{b:02x}")).collect(), size))
}

fn matches(path: &Path, manifest: &Manifest) -> bool {
    sha256_file(path).is_some_and(|(hash, size)| hash == manifest.sha256 && (manifest.size == 0 || size == manifest.size))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use ed25519_dalek::SigningKey;

    use super::*;

    const BASE: &str = "https://channel.test:8443";

    #[derive(Default)]
    struct FakeMachine {
        installed: Option<[u32; 3]>,
        installs_as: Option<[u32; 3]>,
        apps: Vec<RunningApp>,
        install_ok: bool,
        calls: RefCell<Vec<String>>,
    }

    impl Machine for FakeMachine {
        fn installed_version(&self) -> Option<[u32; 3]> {
            let installed = self.calls.borrow().iter().any(|c| c.starts_with("install"));
            if installed && self.install_ok { self.installs_as.or(Some([0, 2, 0])) } else { self.installed }
        }
        fn running_apps(&self) -> Vec<RunningApp> {
            self.apps.clone()
        }
        fn stop(&self, _: &[RunningApp]) {
            self.calls.borrow_mut().push("stop".into());
        }
        fn install(&self, package: &Path) -> (bool, String) {
            self.calls.borrow_mut().push(format!("install {}", package.file_name().unwrap().to_string_lossy()));
            (self.install_ok, String::new())
        }
        fn relaunch(&self, _: &[RunningApp]) {
            self.calls.borrow_mut().push("relaunch".into());
        }
    }

    struct FakeChannel(HashMap<String, Vec<u8>>);

    impl Channel for FakeChannel {
        fn get(&self, url: &str, _: u64) -> Result<Option<Vec<u8>>> {
            Ok(self.0.get(url).cloned())
        }
        fn download(&self, url: &str, to: &Path, _: u64) -> Result<()> {
            fs::write(to, self.0.get(url).ok_or_else(|| anyhow!("404"))?)?;
            Ok(())
        }
    }

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn channel(version: &str, package: &[u8], claimed: Option<&[u8]>) -> FakeChannel {
        let url = format!("{BASE}/{}", elitemic_host::update::package_key(version));
        let claimed = claimed.unwrap_or(package);
        let hash: String = Sha256::digest(claimed).iter().map(|b| format!("{b:02x}")).collect();
        let size = claimed.len();
        let payload = serde_json::json!({"format":1,"version":version,"url":url,"sha256":hash,"size":size,"published_at":"","notes":""}).to_string();
        let mut files = HashMap::new();
        files.insert(format!("{BASE}/{}", manifest_key()), manifest::sign(payload.as_bytes(), &key()).into_bytes());
        files.insert(url, package.to_vec());
        FakeChannel(files)
    }

    fn tick(machine: &FakeMachine, channel: &FakeChannel, name: &str) -> (Outcome, Vec<String>, PathBuf) {
        let provisioning = Provisioning { base_url: BASE.into(), user: "u".into(), password: "p".into(), key: key().verifying_key() };
        let state_dir = std::env::temp_dir().join(format!("elitemic-updater-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&state_dir);
        fs::create_dir_all(&state_dir).unwrap();
        let mut lines = Vec::new();
        let outcome = Tick { provisioning: &provisioning, machine, channel, state_dir: state_dir.clone(), log: &mut |l| lines.push(l.to_string()) }.run();
        (outcome, lines, state_dir)
    }

    fn app() -> RunningApp {
        RunningApp { pid: 42, user: "trainee".into(), session: vec![] }
    }

    #[test]
    fn installs_a_newer_version_and_brings_the_tray_back() {
        let machine = FakeMachine { installed: Some([0, 1, 0]), apps: vec![app()], install_ok: true, ..Default::default() };
        let (outcome, _, dir) = tick(&machine, &channel("0.2.0", b"package", None), "newer");
        assert_eq!(outcome, Outcome::Installed);
        assert_eq!(*machine.calls.borrow(), ["stop", format!("install {}", package_name("0.2.0")).as_str(), "relaunch"]);
        assert!(dir.join(package_name("0.2.0")).exists());
    }

    #[test]
    fn same_version_is_up_to_date_without_download() {
        let machine = FakeMachine { installed: Some([0, 2, 0]), apps: vec![app()], ..Default::default() };
        let (outcome, lines, dir) = tick(&machine, &channel("0.2.0", b"package", None), "same");
        assert_eq!(outcome, Outcome::UpToDate);
        assert!(machine.calls.borrow().is_empty());
        assert!(lines[0].contains("актуально"));
        assert!(fs::read_dir(dir).unwrap().next().is_none());
    }

    #[test]
    fn tampered_package_is_not_installed() {
        let machine = FakeMachine { installed: Some([0, 1, 0]), apps: vec![app()], install_ok: true, ..Default::default() };
        let (outcome, lines, dir) = tick(&machine, &channel("0.2.0", b"evil", Some(b"package")), "tampered");
        assert_eq!(outcome, Outcome::Failed);
        assert!(machine.calls.borrow().is_empty(), "nothing stopped or installed");
        assert!(lines.last().unwrap().contains("отпечаток"));
        assert!(fs::read_dir(dir).unwrap().next().is_none(), "the download is removed");
    }

    #[test]
    fn failed_install_still_brings_the_old_tray_back() {
        let machine = FakeMachine { installed: Some([0, 1, 0]), apps: vec![app()], install_ok: false, ..Default::default() };
        let (outcome, _, _) = tick(&machine, &channel("0.2.0", b"package", None), "failed");
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(machine.calls.borrow().last().unwrap(), "relaunch");
    }

    #[test]
    fn install_that_leaves_the_old_version_is_a_failure() {
        let machine = FakeMachine { installed: Some([0, 1, 0]), installs_as: Some([0, 1, 0]), install_ok: true, ..Default::default() };
        let (outcome, lines, _) = tick(&machine, &channel("0.2.0", b"package", None), "mislabelled");
        assert_eq!(outcome, Outcome::Failed);
        assert!(lines.last().unwrap().starts_with("установка не удалась"));
    }

    #[test]
    fn no_release_on_the_channel() {
        let machine = FakeMachine { installed: Some([0, 1, 0]), ..Default::default() };
        let (outcome, lines, _) = tick(&machine, &FakeChannel(HashMap::new()), "none");
        assert_eq!(outcome, Outcome::UpToDate);
        assert!(lines[0].contains("нет выпуска"));
    }
}
