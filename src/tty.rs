//! Lifetime of the foreground terminal and its input reader.
use crate::STOP;
use anyhow::Result;
use crossterm::{
    event::{self, Event},
    terminal,
};
use std::{
    io::{self, IsTerminal, Write},
    sync::{
        atomic::Ordering,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

pub struct Screen {
    pub mouse: bool,
    pub text_sizing: bool,
    events: Receiver<io::Result<Event>>,
}

impl Screen {
    pub fn enter(mouse: bool, probe: bool) -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let (send, events) = mpsc::sync_channel(0);
        let mut screen = Self {
            mouse,
            text_sizing: false,
            events,
        };
        let mut out = io::stdout().lock();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[?2004h")?;
        if mouse {
            // Button + drag reporting, SGR coordinates. No idle motion events.
            out.write_all(b"\x1b[?1002h\x1b[?1006h")?;
        }
        out.flush()?;
        drop(out);

        // A partial escape sequence can block even a timed Crossterm poll.
        // Keep all reads (including the cursor query) on one thread. The
        // foreground can still handle shutdown and flush positions on time.
        let (ready, sizing) = mpsc::sync_channel(0);
        thread::Builder::new()
            .name("mdr-input".into())
            .spawn(move || {
                if probe {
                    let size = supports_text_sizing();
                    let failed = size.is_err();
                    if ready.send(size).is_err() || failed {
                        return;
                    }
                }
                loop {
                    let event = event::read();
                    let failed = event.is_err();
                    if send.send(event).is_err() || failed {
                        return;
                    }
                }
            })?;
        if probe {
            while !STOP.load(Ordering::Relaxed) {
                if let Some(supported) = receive(&sizing)? {
                    screen.text_sizing = supported;
                    break;
                }
            }
        }
        Ok(screen)
    }

    pub fn poll(&self) -> io::Result<Option<Event>> {
        let event = receive(&self.events);
        // A PTY can disappear before Crossterm first opens the input device.
        // It then returns a generic initialization error instead of EOF.
        if event.is_err() && !io::stdin().is_terminal() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let event = event?;
        // The two sides may be separate PTYs. Losing only the output side
        // won't wake a blocked input reader.
        if event.is_none() && !io::stdout().is_terminal() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(event)
    }
}

fn receive<T>(rx: &Receiver<io::Result<T>>) -> io::Result<Option<T>> {
    match rx.recv_timeout(Duration::from_millis(100)) {
        Ok(result) => result.map(Some),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => {
            Err(io::Error::other("terminal input thread stopped"))
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        if self.mouse {
            let _ = out.write_all(b"\x1b[?1006l\x1b[?1002l");
        }
        let _ = out.write_all(b"\x1b[?2004l\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        let _ = terminal::disable_raw_mode();
    }
}

// A terminal that ignores OSC 66 would silently drop the entire exponent.
// Probe width and scale on the empty alternate screen. From column one
// each space must advance two cells. Crossterm preserves unrelated keys.
fn supports_text_sizing() -> io::Result<bool> {
    io::stdout().write_all(b"\x1b[H\x1b]66;w=2; \x1b\\\x1b]66;s=2; \x1b\\")?;
    match crossterm::cursor::position() {
        Ok(pos) => Ok(pos == (4, 0)),
        Err(e) if terminal_closed(&e) => Err(e),
        Err(_) => Ok(false),
    }
}

fn terminal_closed(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::UnexpectedEof
        || matches!(
            e.raw_os_error(),
            Some(libc::EIO | libc::ENXIO | libc::ENODEV)
        )
}

// Only treat terminal errors as a normal exit for full-screen readers.
pub fn finish(result: Result<(), impl Into<anyhow::Error>>) -> Result<()> {
    match result.map_err(Into::into) {
        Err(e) if e.downcast_ref::<io::Error>().is_some_and(terminal_closed) => Ok(()),
        other => other,
    }
}
