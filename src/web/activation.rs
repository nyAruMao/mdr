//! The focused Wayland surface and input serial belong to the terminal.
//! An opt-in Kitty watcher can request a fresh token on the reader's behalf.
#[cfg(target_os = "linux")]
pub(super) fn kitty() -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{
        env,
        io::{self, Read, Write},
        os::{
            linux::net::SocketAddrExt,
            unix::net::{SocketAddr, UnixListener},
        },
        process, thread,
        time::{Duration, Instant},
    };
    if env::var("MDR_KITTY_ACTIVATION").as_deref() != Ok("1")
        || env::var_os("WAYLAND_DISPLAY").is_none()
        || env::var_os("KITTY_WINDOW_ID").is_none()
    {
        return None;
    }
    let kitty_pid = env::var("KITTY_PID").ok()?.parse().ok()?;
    let request = format!("{}.{}", process::id(), crate::session::random(16));
    // Abstract sockets disappear on close, including on terminal hangup.
    let addr = SocketAddr::from_abstract_name(format!("mdr.{request}")).ok()?;
    let listener = UnixListener::bind_addr(&addr).ok()?;
    listener.set_nonblocking(true).ok()?;
    {
        let mut out = io::stdout().lock();
        write!(
            out,
            "\x1b]1337;SetUserVar=mdr_activation={}\x07\x1b]1337;SetUserVar=mdr_activation\x07",
            STANDARD.encode(request)
        )
        .ok()?;
        out.flush().ok()?;
    }
    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        match listener.accept() {
            Ok((peer, _)) if !from_kitty(&peer, kitty_pid) => continue,
            Ok((peer, _)) => {
                peer.set_read_timeout(Some(until.saturating_duration_since(Instant::now())))
                    .ok()?;
                let mut token = String::new();
                peer.take(4097).read_to_string(&mut token).ok()?;
                return (!token.is_empty() && token.len() <= 4096 && !token.contains('\0'))
                    .then_some(token);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(3))
            }
            Err(_) => return None,
        }
    }
    None
}

// The watcher checks the foreground process at its end. Check the other
// direction too: Linux abstract socket names can be listed by other clients.
#[cfg(target_os = "linux")]
fn from_kitty(peer: &std::os::unix::net::UnixStream, pid: libc::pid_t) -> bool {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let size = size_of::<libc::ucred>() as libc::socklen_t;
    let mut len = size;
    // SAFETY: the stream owns the descriptor and both output pointers
    // reference writable storage of the sizes required by SO_PEERCRED.
    unsafe {
        libc::getsockopt(
            peer.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        ) == 0
            && len == size
            && cred.uid == libc::getuid()
            && cred.pid == pid
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) fn kitty() -> Option<String> {
    None
}
