//! Sound-server work off the UI thread, the link to the plugin, and the recorder that keeps
//! the virtual microphone running while the window is open (PipeWire only runs a filter
//! somebody records from, and the meter would otherwise freeze).

use std::env;
use std::fs;
use std::path::Path;
use std::process;
#[cfg(unix)]
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::Context;
use elitemic_dsp::Params;
use elitemic_host::link::Link;
use elitemic_host::mic::{self, Status};

use crate::demo;

pub enum Request {
    Refresh,
    Start { source: Option<String>, params: Params, make_default: bool },
    MakeDefault,
}

pub enum Reply {
    Status(Result<Status, String>),
    Failed(String),
}

pub struct Backend {
    tx: Sender<Request>,
    rx: Receiver<Reply>,
    pub link: Option<Link>,
    link_tried: Instant,
    #[cfg(unix)]
    keepalive: Option<Child>,
    #[cfg(windows)]
    keepalive: Option<(String, mic::Recorder)>,
    live: bool,
}

type Handler = fn(Request, &mut dyn FnMut(Reply));

fn worker(ctx: Context, handle: Handler) -> (Sender<Request>, Receiver<Reply>) {
    let (tx, requests) = channel();
    let (replies, rx) = channel();
    thread::spawn(move || {
        for request in requests {
            handle(request, &mut |reply| {
                let _ = replies.send(reply);
                ctx.request_repaint();
            });
        }
    });
    (tx, rx)
}

#[cfg(unix)]
fn start(source: Option<&str>, params: Params, make_default: bool) -> Result<()> {
    mic::on(&mic::OnOptions { source, plugin: None, params })?;
    if make_default {
        // Shown as "not the default" with a fix button if it fails.
        let _ = mic::set_default();
    }
    Ok(())
}

#[cfg(unix)]
fn make_default() -> Result<()> {
    mic::set_default()
}

/// The installer puts the filter on every microphone, so choosing a headset only makes it the
/// default microphone: no administrator rights. A headset plugged in later gets the filter
/// from the SYSTEM task `EliteMic\Attach`, which a user may start; only without that task
/// (a development build) the filter is put on behind a UAC prompt.
#[cfg(windows)]
fn start(source: Option<&str>, _params: Params, _default: bool) -> Result<()> {
    let status = mic::status()?;
    let target = source.map(str::to_string).or(status.default_source.clone()).ok_or_else(|| anyhow::anyhow!("Микрофон не найден"))?;
    if status.is_filtered(&target) {
        return mic::set_default_microphone(&target);
    }
    unsupported(&target)?;
    if mic::request_attach().is_ok() {
        anyhow::bail!("EliteMic подключается к этому микрофону — подождите минуту. Если идёт звонок или запись, подключится после них");
    }
    mic::run_elevated(&["on", "--source", &target]).map_err(|e| if e.to_string().contains("not granted") { anyhow::anyhow!("Нужны права администратора") } else { e })?;
    mic::set_default_microphone(&target)
}

/// A microphone EliteMic cannot go on (Waves effects, Windows 10 with the driver's effects...).
#[cfg(windows)]
fn unsupported(id: &str) -> Result<()> {
    match mic::blocker(id) {
        Some(reason) => anyhow::bail!("EliteMic не может работать с этим микрофоном: {reason}"),
        None => Ok(()),
    }
}

#[cfg(windows)]
fn make_default() -> Result<()> {
    let status = mic::status()?;
    if status.master.is_none() {
        if let Some(id) = &status.default_source {
            unsupported(id)?;
        }
    }
    let master = status.master.ok_or_else(|| anyhow::anyhow!("EliteMic не подключён ни к одному микрофону. Подключите USB-гарнитуру"))?;
    mic::set_default_microphone(&master)
}

fn live(request: Request, send: &mut dyn FnMut(Reply)) {
    let result = match request {
        Request::Refresh => Ok(()),
        Request::Start { source, params, make_default } => start(source.as_deref(), params, make_default),
        Request::MakeDefault => make_default(),
    };
    if let Err(error) = result {
        send(Reply::Failed(format!("{error:#}")));
    }
    send(Reply::Status(mic::status().map_err(|e| format!("{e:#}"))));
}

fn preview(_: Request, send: &mut dyn FnMut(Reply)) {
    send(Reply::Status(Ok(demo::status())));
}

impl Backend {
    pub fn live(ctx: &Context) -> Self {
        let (tx, rx) = worker(ctx.clone(), live);
        Self { tx, rx, link: Link::open().ok(), link_tried: Instant::now(), keepalive: None, live: true }
    }

    pub fn demo(ctx: &Context, wav: &Path) -> Result<Self> {
        let path = env::temp_dir().join(format!("elitemic-demo-{}.link", process::id()));
        let _ = fs::remove_file(&path);
        let link = Link::open_at(&path)?;
        demo::spawn(wav, path)?;
        let (tx, rx) = worker(ctx.clone(), preview);
        Ok(Self { tx, rx, link: Some(link), link_tried: Instant::now(), keepalive: None, live: false })
    }

    pub fn send(&mut self, request: Request) {
        if matches!(request, Request::Start { .. }) {
            self.keep_alive(None);
        }
        let _ = self.tx.send(request);
    }

    pub fn replies(&self) -> Vec<Reply> {
        self.rx.try_iter().collect()
    }

    /// The link file appears only once the filter is installed (Windows: by the elevated
    /// `elitemic on`), so keep trying to open it.
    pub fn ensure_link(&mut self) {
        if self.live && self.link.is_none() && self.link_tried.elapsed() > Duration::from_secs(1) {
            self.link_tried = Instant::now();
            self.link = Link::open().ok();
        }
    }

    /// Records from `target` (the virtual mic on Linux, the filtered headset on Windows) while
    /// the window is open, so the filter runs and the meter moves; `None` stops.
    #[cfg(unix)]
    pub fn keep_alive(&mut self, target: Option<&str>) {
        if !self.live {
            return;
        }
        if let Some(child) = self.keepalive.as_mut() {
            if !matches!(child.try_wait(), Ok(None)) {
                self.keepalive = None;
            }
        }
        match (target.is_some(), self.keepalive.take()) {
            (true, None) => {
                self.keepalive = Command::new("parec")
                    .args([&format!("--device={}", mic::SOURCE), "--rate=48000", "--channels=1", "--format=s16le", "--latency-msec=100"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok();
            }
            (true, Some(child)) => self.keepalive = Some(child),
            (false, Some(mut child)) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            (false, None) => {}
        }
    }

    #[cfg(windows)]
    pub fn keep_alive(&mut self, target: Option<&str>) {
        if !self.live {
            return;
        }
        let Some(id) = target else {
            self.keepalive = None;
            return;
        };
        if !matches!(&self.keepalive, Some((current, recorder)) if current == id && recorder.is_running()) {
            self.keepalive = None;
            self.keepalive = Some((id.to_string(), mic::Recorder::start(id)));
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.keep_alive(None);
    }
}
