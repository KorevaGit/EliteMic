//! One window, one tray and one tray menu per user. Each claims an abstract unix socket; a
//! second copy sends its request (`show`, `quit`, `close`) to the first one instead of starting.
//! Abstract sockets are visible to every local user, so only the same user (or root, the
//! updater) is listened to.

use std::io::{Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::fd::AsRawFd;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::thread;
use std::time::Duration;

#[derive(Clone, Copy)]
pub enum Role {
    Window,
    Tray,
    Menu,
}

fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED fills a ucred of the given length on a connected unix socket.
    let ok = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len) } == 0;
    ok.then_some(cred.uid)
}

fn address(role: Role) -> SocketAddr {
    let name = match role {
        Role::Window => "window",
        Role::Tray => "tray",
        Role::Menu => "menu",
    };
    let uid = unsafe { libc::getuid() };
    SocketAddr::from_abstract_name(format!("elitemic-{name}-{uid}")).expect("abstract socket name")
}

/// Becomes the running copy and calls `handle` with every request from later copies;
/// `None` if another copy already runs.
pub fn claim(role: Role, handle: impl Fn(&str) + Send + 'static) -> Option<()> {
    let listener = UnixListener::bind_addr(&address(role)).ok()?;
    thread::spawn(move || {
        let me = unsafe { libc::getuid() };
        for stream in listener.incoming().flatten() {
            if !peer_uid(&stream).is_some_and(|uid| uid == me || uid == 0) {
                continue;
            }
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
