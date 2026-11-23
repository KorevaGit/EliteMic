//! Tray icon transport, ported from Linux EliteSIP (`Shell/StatusNotifierIcon*.cs`): the XApp
//! status icon on Cinnamon (Mint), a StatusNotifierItem elsewhere. Neither exports a DBusMenu:
//! a right click opens EliteMic's own themed menu window, so the menu looks like the product
//! instead of the panel's GTK menu.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{connection, Connection};
use zbus::names::BusName;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedObjectPath;

const ITEM_PATH: &str = "/StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const XAPP_ROOT: &str = "/org/x/StatusIcon";
const XAPP_PATH: &str = "/org/x/StatusIcon/Icon";
const XAPP_MONITOR: &str = "org.x.StatusIconMonitor.";

type Pixmap = Vec<(i32, i32, Vec<u8>)>;

pub struct Handlers {
    pub activate: Box<dyn Fn() + Send + Sync>,
    pub menu: Box<dyn Fn(i32, i32) + Send + Sync>,
}

#[derive(Default)]
struct Look {
    tooltip: String,
    /// ARGB32, network byte order, as StatusNotifierItem wants it.
    argb: Vec<u8>,
    size: i32,
    png: String,
}

struct Sni {
    look: Arc<Mutex<Look>>,
    handlers: Arc<Handlers>,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Sni {
    fn activate(&self, _x: i32, _y: i32) {
        (self.handlers.activate)();
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        (self.handlers.activate)();
    }

    fn context_menu(&self, x: i32, y: i32) {
        (self.handlers.menu)(x, y);
    }

    fn scroll(&self, _delta: i32, _orientation: String) {}

    #[zbus(property)]
    fn category(&self) -> String {
        "Hardware".into()
    }

    #[zbus(property)]
    fn id(&self) -> String {
        "elitemic".into()
    }

    #[zbus(property)]
    fn title(&self) -> String {
        "EliteMic".into()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "Active".into()
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    /// No DBusMenu: hosts send ContextMenu(x, y) instead.
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/").expect("root path")
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Pixmap {
        let look = self.look.lock().unwrap();
        if look.size > 0 {
            vec![(look.size, look.size, look.argb.clone())]
        } else {
            Vec::new()
        }
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Pixmap {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Pixmap {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Pixmap, String, String) {
        (String::new(), Vec::new(), "EliteMic".into(), self.look.lock().unwrap().tooltip.clone())
    }

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Cinnamon's own status icon protocol: with it Cinnamon draws the icon itself and hands the
/// clicks (with screen coordinates) to us instead of building a GTK menu for a bridged SNI.
struct XApp {
    look: Arc<Mutex<Look>>,
    handlers: Arc<Handlers>,
    icon_size: i32,
}

#[zbus::interface(name = "org.x.StatusIcon")]
impl XApp {
    fn button_press(&self, x: i32, y: i32, button: u32, _time: u32, _panel_position: i32) {
        if button == 3 {
            (self.handlers.menu)(x, y);
        }
    }

    fn button_release(&self, _x: i32, _y: i32, button: u32, _time: u32, _panel_position: i32) {
        if button == 1 {
            (self.handlers.activate)();
        }
    }

    fn scroll(&self, _delta: i32, _orientation: u32, _time: u32) {}

    #[zbus(property)]
    fn name(&self) -> String {
        "elitemic".into()
    }

    #[zbus(property)]
    fn icon_name(&self) -> String {
        self.look.lock().unwrap().png.clone()
    }

    #[zbus(property)]
    fn tooltip_text(&self) -> String {
        self.look.lock().unwrap().tooltip.clone()
    }

    #[zbus(property)]
    fn label(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn visible(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn icon_size(&self) -> i32 {
        self.icon_size
    }

    #[zbus(property)]
    fn set_icon_size(&mut self, size: i32) {
        self.icon_size = size.clamp(8, 512);
    }

    #[zbus(property)]
    fn primary_menu_is_open(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn secondary_menu_is_open(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn metadata(&self) -> String {
        "{\"highlight-both-menus\":false}".into()
    }
}

pub struct TrayIcon {
    connection: Connection,
    look: Arc<Mutex<Look>>,
    xapp: bool,
    images: PathBuf,
    generation: u32,
}

fn cinnamon(dbus: &DBusProxy) -> bool {
    let monitor = dbus.list_names().is_ok_and(|names| names.iter().any(|n| n.as_str().starts_with(XAPP_MONITOR)));
    monitor || env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_lowercase().contains("cinnamon"))
}

impl TrayIcon {
    pub fn start(handlers: Handlers) -> zbus::Result<Self> {
        let handlers = Arc::new(handlers);
        let look = Arc::new(Mutex::new(Look::default()));
        let probe = Connection::session()?;
        let xapp = cinnamon(&DBusProxy::new(&probe)?);
        drop(probe);
        let pid = process::id();
        let connection = if xapp {
            connection::Builder::session()?
                .name(format!("org.x.StatusIcon.elitemic_{pid}"))?
                .serve_at(XAPP_ROOT, zbus::fdo::ObjectManager)?
                .serve_at(XAPP_PATH, XApp { look: look.clone(), handlers, icon_size: 24 })?
                .build()?
        } else {
            let name = format!("org.kde.StatusNotifierItem-{pid}-1");
            let connection = connection::Builder::session()?.name(name.clone())?.serve_at(ITEM_PATH, Sni { look: look.clone(), handlers })?.build()?;
            register_with_watcher(connection.clone(), name);
            connection
        };
        let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(env::temp_dir);
        let images = runtime.join(format!("elitemic-tray-{pid}"));
        Ok(Self { connection, look, xapp, images, generation: 0 })
    }

    /// `rgba` is square, `size` px on a side.
    pub fn update(&mut self, tooltip: &str, size: usize, rgba: &[u8]) {
        {
            let mut look = self.look.lock().unwrap();
            look.tooltip = tooltip.to_string();
            look.size = size as i32;
            look.argb = rgba.as_chunks::<4>().0.iter().flat_map(|c| [c[3], c[0], c[1], c[2]]).collect();
        }
        if self.xapp {
            // Cinnamon caches icons by file name: alternate two names so a change shows.
            self.generation += 1;
            let path = self.images.join(format!("icon-{}.png", self.generation % 2));
            let written = fs::create_dir_all(&self.images)
                .and_then(|_| fs::set_permissions(&self.images, fs::Permissions::from_mode(0o700)))
                .and_then(|_| fs::write(&path, png(size, rgba)));
            if written.is_ok() {
                self.look.lock().unwrap().png = path.to_string_lossy().into_owned();
            }
            if let Ok(iface) = self.connection.object_server().interface::<_, XApp>(XAPP_PATH) {
                let emitter = iface.signal_emitter();
                let xapp = iface.get();
                let _ = zbus::block_on(xapp.icon_name_changed(emitter));
                let _ = zbus::block_on(xapp.tooltip_text_changed(emitter));
            }
        } else if let Ok(iface) = self.connection.object_server().interface::<_, Sni>(ITEM_PATH) {
            let emitter = iface.signal_emitter();
            let _ = zbus::block_on(Sni::new_icon(emitter));
            let _ = zbus::block_on(Sni::new_tool_tip(emitter));
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.images);
    }
}

/// Registers now and again whenever the watcher (the panel) restarts or comes up late.
fn register_with_watcher(connection: Connection, name: String) {
    thread::spawn(move || {
        let Ok(dbus) = DBusProxy::new(&connection) else { return };
        let mut owner = None;
        loop {
            let current = BusName::try_from(WATCHER).ok().and_then(|w| dbus.get_name_owner(w).ok()).map(|o| o.to_string());
            if current.is_some() && current != owner {
                let registered = connection.call_method(Some(WATCHER), "/StatusNotifierWatcher", Some(WATCHER), "RegisterStatusNotifierItem", &(name.as_str(),));
                if registered.is_ok() {
                    owner = current;
                }
            } else if current.is_none() {
                owner = None;
            }
            thread::sleep(Duration::from_secs(3));
        }
    });
}

/// Minimal PNG (stored deflate blocks): the XApp icon is a file name, not pixels.
pub fn png(size: usize, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let crc = crc32(&out[start..]);
        out.extend(crc.to_be_bytes());
    }
    let mut raw = Vec::with_capacity(size * (size * 4 + 1));
    for row in rgba.chunks_exact(size * 4) {
        raw.push(0);
        raw.extend(row);
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push((i + 1 == blocks.len()) as u8);
        zlib.extend((block.len() as u16).to_le_bytes());
        zlib.extend((!(block.len() as u16)).to_le_bytes());
        zlib.extend(*block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend(((b << 16) | a).to_be_bytes());
    let mut header = Vec::new();
    header.extend((size as u32).to_be_bytes());
    header.extend((size as u32).to_be_bytes());
    header.extend([8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}
