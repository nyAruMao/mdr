//! A terminal-launched reader owns its snapshot and outlives the launching PTY.
use crate::STOP;
use anyhow::{Context, Result, ensure};
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use tiny_http::Request;

// Both --html and O wait for the server URL before opening the browser.
pub fn launch(
    path: &Path,
    root: &Path,
    text: &str,
    images: bool,
    progress: bool,
    block: Option<usize>,
) -> Result<()> {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.args(["--html", "--no-open", "--browser-root"])
        .arg(root)
        // Activation belongs to the opener only, never the HTTP service.
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if !images {
        cmd.args(["--images", "off"]);
    }
    if !progress {
        cmd.arg("--no-progress");
    }
    cmd.arg("--").arg(path);
    let mut child = spawn_detached(&mut cmd)?;
    let result = start_reader(&mut child, text, block);
    if result.is_err() {
        // Do not leave failed handoffs serving an unread snapshot for 90 s.
        // SAFETY: the un-reaped child still owns this PID.
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        let _ = child.wait();
    }
    // On success the foreground reader exits. The server owns its lifetime.
    result
}

fn start_reader(child: &mut Child, text: &str, block: Option<usize>) -> Result<()> {
    child.stdin.take().unwrap().write_all(text.as_bytes())?;
    let mut url = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut url)?;
    ensure!(
        url.starts_with("http://127.0.0.1:"),
        "Browser reader failed to start"
    );
    let mut url = url.trim_end().to_owned();
    let token = if let Some(block) = block {
        url.push_str(&format!("?block={block}"));
        super::activation::kitty()
    } else {
        writeln!(io::stdout(), "{url}")?;
        None
    };
    let mut opener = spawn_opener(&url, token).context("could not open browser")?;
    // Desktop dispatchers normally return immediately. Some xdg-open
    // implementations exec the browser itself and live as long as its window.
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        if let Some(status) = opener.try_wait()? {
            ensure!(status.success(), "Browser opener failed ({status})");
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

// The opener also needs its own session. A terminal can deliver SIGHUP
// to the launching process group before the opener has read its URL.
fn spawn_detached(cmd: &mut Command) -> io::Result<Child> {
    // SAFETY: setsid is async-signal-safe between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
}

fn spawn_opener(url: &str, token: Option<String>) -> io::Result<Child> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut command = Command::new(opener);
    if let Some(token) = token {
        command.env("XDG_ACTIVATION_TOKEN", token);
    }
    spawn_detached(
        command
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
}

pub fn open_browser(url: &str) -> io::Result<()> {
    let mut child = spawn_opener(url, None)?;
    thread::spawn(move || child.wait());
    Ok(())
}

// Each page holds an EventSource connection. Background tabs can throttle
// JavaScript timers indefinitely, so probe the connection from the server.
pub struct Tabs(Mutex<Instant>);

impl Tabs {
    pub fn new() -> Self {
        // Allow for a cold browser start, but clean up failed launches.
        Self(Mutex::new(Instant::now() + Duration::from_secs(90)))
    }

    pub fn expired(&self) -> bool {
        Instant::now() >= *self.0.lock().unwrap()
    }

    pub(super) fn connect(self: &Arc<Self>, request: Request) {
        let tabs = self.clone();
        thread::spawn(move || {
            let mut stream = request.into_writer();
            let headers = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n";
            if stream.write_all(headers).is_err() {
                return;
            }
            while !STOP.load(Ordering::Relaxed)
                && stream
                    .write_all(b": tab\n\n")
                    .and_then(|_| stream.flush())
                    .is_ok()
            {
                // Allow a reload, link navigation or EventSource reconnect.
                *tabs.0.lock().unwrap() = Instant::now() + Duration::from_secs(6);
                thread::sleep(Duration::from_secs(1));
            }
        });
    }
}
