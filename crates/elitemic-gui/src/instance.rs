//! One window and one tray per user. Each claims an abstract unix socket; a second copy sends
//! its request (`show`, `quit`) to the first one instead of starting.

use std::io::{Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::thread;
use std::time::Duration;

#[derive(Clone, Copy)]
pub enum Role {
    Window,
    Tray,
}

fn address(role: Role) -> SocketAddr {
    let name = match role {
        Role::Window => "window",
        Role::Tray => "tray",
    };
    let uid = unsafe { libc::getuid() };
    SocketAddr::from_abstract_name(format!("elitemic-{name}-{uid}")).expect("abstract socket name")
}

/// Becomes the running copy and calls `handle` with every request from later copies;
/// `None` if another copy already runs.
pub fn claim(role: Role, handle: impl Fn(&str) + Send + 'static) -> Option<()> {
    let listener = UnixListener::bind_addr(&address(role)).ok()?;
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut message = String::new();
            let _ = stream.take(64).read_to_string(&mut message);
            handle(message.trim());
        }
    });
    Some(())
}

/// Sends `message` to the running copy; false if none runs.
pub fn send(role: Role, message: &str) -> bool {
    UnixStream::connect_addr(&address(role)).and_then(|mut s| s.write_all(message.as_bytes())).is_ok()
}

pub fn running(role: Role) -> bool {
    send(role, "ping")
}
