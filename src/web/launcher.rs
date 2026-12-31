//! A terminal-launched reader owns its snapshot and outlives the launching PTY.
use crate::{STOP, links::Document, session::Session};
use anyhow::{Result, ensure};
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, Weak, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use tiny_http::Request;

#[derive(Default)]
pub struct Launcher {
    readers: Vec<Browser>,
}

struct Browser {
    document: Weak<Document>,
    url: String,
    waiter: thread::JoinHandle<()>,
}

impl Launcher {
    pub fn open(&mut self, source: &Session, block: usize, images: bool) -> Result<()> {
        // A linked file can be evicted and reopened with the same number
        // but different contents. Only reuse the exact snapshot.
        self.readers
            .retain(|b| !b.waiter.is_finished() && b.document.strong_count() > 0);
        let document = Arc::downgrade(&source.file);
        let browser = match self.readers.iter().find(|b| b.document.ptr_eq(&document)) {
            Some(browser) => browser,
            None => {
                let (url, waiter) = launch(
                    &source.path,
                    &source.library.root,
                    source.doc.text(),
                    images,
                    source.progress.is_some(),
                )?;
                self.readers.push(Browser {
                    document,
                    url,
                    waiter,
                });
                self.readers.last().unwrap()
            }
        };
        open_browser(&format!("{}?block={block}", browser.url))?;
        Ok(())
    }
}

// Both --html and O wait for the server URL before opening the browser.
pub fn launch(
    path: &Path,
    root: &Path,
    text: &str,
    images: bool,
    progress: bool,
) -> Result<(String, thread::JoinHandle<()>)> {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.args(["--html", "--no-open", "--browser-root"])
        .arg(root)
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
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    // Reap the child if the terminal outlives it. Dropping this handle
    // detaches the waiter and leaves the browser process running.
    let waiter = thread::spawn(move || {
        let _ = child.wait();
    });
    input.write_all(text.as_bytes())?;
    drop(input);
    let mut url = String::new();
    BufReader::new(output).read_line(&mut url)?;
    ensure!(
        url.starts_with("http://127.0.0.1:"),
        "Browser reader failed to start"
    );
    Ok((url.trim_end().to_owned(), waiter))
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

pub fn open_browser(url: &str) -> io::Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = spawn_detached(
        Command::new(opener)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )?;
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
