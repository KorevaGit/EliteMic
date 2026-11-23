//! The real machine: dpkg, /proc, systemd-run, apt-get (EliteRec's `SystemdMachine`).

use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use elitemic_host::update::parse_version;

use crate::run::{Channel, Machine, RunningApp};

pub const APP: &str = "/usr/bin/elitemic-gui";
/// What starting the tray in the user's graphical session needs (taken from the closed process).
const SESSION: &[&str] = &["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", "HOME", "LANG", "LANGUAGE", "LC_ALL"];

fn systemd() -> bool {
    Path::new("/run/systemd/system").is_dir()
}

fn run(program: &str, args: &[&str]) -> (i32, String) {
    match Command::new(program).args(args).output() {
        Ok(out) => (out.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))),
        Err(error) => (127, error.to_string()),
    }
}

fn is_elitemic(pid: u32) -> bool {
    fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|t| {
        let t = t.to_string_lossy();
        t == APP || t == format!("{APP} (deleted)")
    })
}

pub struct System;

impl Machine for System {
    fn installed_version(&self) -> Option<[u32; 3]> {
        let (code, out) = run("dpkg-query", &["-W", "-f=${Version}", "elitemic"]);
        (code == 0).then(|| parse_version(&out)).flatten()
    }

    fn running_apps(&self) -> Vec<RunningApp> {
        let mut apps = Vec::new();
        for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            if !is_elitemic(pid) {
                continue;
            }
            let Some(uid) = fs::read_to_string(format!("/proc/{pid}/status"))
                .ok()
                .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1).map(str::to_string)))
            else {
                continue;
            };
            let (code, user) = run("id", &["-nu", &uid]);
            if code != 0 {
                continue;
            }
            let session = fs::read(format!("/proc/{pid}/environ"))
                .map(|env| {
                    env.split(|b| *b == 0)
                        .filter_map(|pair| std::str::from_utf8(pair).ok()?.split_once('='))
                        .filter(|(k, _)| SESSION.contains(k))
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            apps.push(RunningApp { pid, user: user.trim().to_string(), session });
        }
        apps
    }

    fn stop(&self, apps: &[RunningApp]) {
        for app in apps {
            unsafe { libc::kill(app.pid as i32, libc::SIGTERM) };
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while apps.iter().any(|a| is_elitemic(a.pid)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(200));
        }
        for app in apps.iter().filter(|a| is_elitemic(a.pid)) {
            unsafe { libc::kill(app.pid as i32, libc::SIGKILL) };
        }
    }

    fn install(&self, package: &Path) -> (bool, String) {
        let package = package.to_string_lossy();
        let apt = ["/usr/bin/apt-get", "install", "--yes", "-o", "DPkg::Lock::Timeout=600", "-o", "Dpkg::Options::=--force-confdef", "-o", "Dpkg::Options::=--force-confold", &package];
        // The service itself is sandboxed (ProtectSystem=strict): install in a unit of its own, as
        // EliteSIP and EliteRec do; --wait keeps this tick until the install is over.
        let (code, out) = if systemd() {
            let mut args = vec!["--wait", "--pipe", "--collect", "--quiet", "--unit=elitemic-install", "--service-type=exec", "--property=RuntimeMaxSec=30min", "--setenv=DEBIAN_FRONTEND=noninteractive"];
            args.extend(apt);
            run("systemd-run", &args)
        } else {
            let out = Command::new(apt[0]).args(&apt[1..]).env("DEBIAN_FRONTEND", "noninteractive").output();
            match out {
                Ok(o) => (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))),
                Err(e) => (127, e.to_string()),
            }
        };
        (code == 0, out)
    }

    fn relaunch(&self, apps: &[RunningApp]) {
        let mut done: Vec<&str> = Vec::new();
        for app in apps {
            if done.contains(&app.user.as_str()) {
                continue;
            }
            done.push(&app.user);
            let env: Vec<String> = app.session.iter().map(|(k, v)| format!("{k}={v}")).collect();
            let mut code = 1;
            if systemd() {
                let machine = format!("{}@", app.user);
                let mut args = vec!["--user", "-M", machine.as_str(), "--collect", "--quiet"];
                let setenv: Vec<String> = env.iter().map(|e| format!("--setenv={e}")).collect();
                args.extend(setenv.iter().map(String::as_str));
                args.extend([APP, "--tray", "--no-mic"]);
                code = run("systemd-run", &args).0;
            }
            if code != 0 {
                let mut args = vec!["-u", app.user.as_str(), "--", "env"];
                args.extend(env.iter().map(String::as_str));
                args.extend(["setsid", "-f", APP, "--tray", "--no-mic"]);
                code = run("runuser", &args).0;
            }
            eprintln!("{}", if code == 0 { format!("EliteMic снова в трее у {}", app.user) } else { format!("EliteMic не поднялся у {}", app.user) });
        }
    }
}

pub struct Https {
    agent: ureq::Agent,
    authorization: String,
}

impl Https {
    pub fn new(user: &str, password: &str) -> Self {
        use base64::Engine;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30 * 60)))
            .timeout_connect(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .https_only(true)
            // The system's certificate store (ca-certificates), as curl and apt use it.
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
            .build()
            .new_agent();
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        Self { agent, authorization: format!("Basic {token}") }
    }

    fn fetch(&self, url: &str) -> Result<ureq::http::Response<ureq::Body>> {
        self.agent.get(url).header("Authorization", &self.authorization).call().map_err(|e| anyhow!("канал недоступен: {e}"))
    }
}

impl Channel for Https {
    fn get(&self, url: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let response = self.fetch(url)?;
        match response.status().as_u16() {
            404 => Ok(None),
            200 => Ok(Some(response.into_body().into_with_config().limit(limit).read_to_vec().map_err(|e| anyhow!("манифест: {e}"))?)),
            code => bail!("канал ответил {code}"),
        }
    }

    fn download(&self, url: &str, to: &Path, limit: u64) -> Result<()> {
        let response = self.fetch(url)?;
        let code = response.status().as_u16();
        if code != 200 {
            bail!("пакет: ответ {code}");
        }
        let mut reader = response.into_body().into_with_config().limit(limit).reader();
        let mut file = fs::File::create(to)?;
        std::io::copy(&mut reader, &mut file).map_err(|e| anyhow!("пакет больше заявленного или оборван: {e}"))?;
        Ok(())
    }
}
