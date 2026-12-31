//! A terminal-launched reader owns its snapshot and outlives the launching PTY.
use crate::{STOP, links::Document, session::Session};
use anyhow::{Result, ensure};
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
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
                self.readers.push(Browser::launch(source, images)?);
                self.readers.last().unwrap()
            }
        };
        super::open_browser(&format!("{}?block={block}", browser.url))?;
        Ok(())
    }
}

impl Browser {
    fn launch(source: &Session, images: bool) -> Result<Self> {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.args(["--html", "--no-open", "--browser-root"])
            .arg(&source.library.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if !images {
            cmd.args(["--images", "off"]);
        }
        if source.progress.is_none() {
            cmd.arg("--no-progress");
        }
        cmd.arg("--").arg(&source.path);
        // SAFETY: setsid is async-signal-safe. Run it in the child before
        // exec so terminal hangups and foreground signals stay in the pager.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        // Reap the child if the terminal outlives it. Dropping this handle
        // detaches the waiter and leaves the browser process running.
        let waiter = thread::spawn(move || {
            let _ = child.wait();
        });
        input.write_all(source.doc.text().as_bytes())?;
        drop(input);
        let mut url = String::new();
        BufReader::new(output).read_line(&mut url)?;
        ensure!(
            url.starts_with("http://127.0.0.1:"),
            "Browser reader failed to start"
        );
        Ok(Self {
            document: Arc::downgrade(&source.file),
            url: url.trim_end().to_owned(),
            waiter,
        })
    }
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
