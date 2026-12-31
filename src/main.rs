mod code;
mod document;
mod layout;
mod links;
mod math;
mod pager;
mod picture;
mod preview;
mod progress;
mod session;
mod state;
mod tty;
mod web;
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use document::Index;
use session::Session;
use std::{
    env, fs,
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    thread,
    time::Duration,
};

#[derive(Clone, Copy, ValueEnum)]
enum Images {
    Auto,
    Kitty,
    Off,
}

fn kitty_terminal() -> bool {
    env::var_os("KITTY_WINDOW_ID").is_some() || env::var("TERM").is_ok_and(|s| s == "xterm-kitty")
}

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Markdown file or - for stdin
    #[arg(required_unless_present_any=["selection","sessions"], conflicts_with_all=["selection","sessions"])]
    file: Option<PathBuf>,
    /// Open a browser reader in the background
    #[arg(long, group = "mode")]
    html: bool,
    // Internal handoff from --html or O. Stdin carries the Markdown source,
    // while the file argument supplies its canonical identity for progress.
    #[arg(long, hide = true, requires = "no_open")]
    browser_root: Option<PathBuf>,
    /// Monitor selections for this document in a separate terminal
    #[arg(long, conflicts_with_all=["sessions","selection","plain","no_open"])]
    watch: bool,
    /// Serve in the foreground and print the local URL
    #[arg(long, requires = "html")]
    no_open: bool,
    /// Print without the full-screen pager
    #[arg(long, group = "mode")]
    plain: bool,
    /// Disable ANSI styling and external OSC 8 links
    #[arg(long)]
    no_style: bool,
    /// Leave terminal mouse events to the emulator
    #[arg(long)]
    no_mouse: bool,
    /// Start at the beginning without reading or writing local reading progress
    #[arg(long, conflicts_with_all=["sessions","selection"])]
    no_progress: bool,
    /// Image and terminal math graphics mode
    #[arg(long, value_enum, default_value = "auto")]
    images: Images,
    /// List live sessions as JSON
    #[arg(long, group = "mode")]
    sessions: bool,
    /// Read a selection by session ID or exact selection ID
    #[arg(long,group="mode",num_args=0..=1,default_missing_value="",value_name="ID")]
    selection: Option<String>,
    /// Include enclosing Markdown blocks in the JSON response
    #[arg(long, requires = "selection")]
    context: bool,
}
fn run() -> Result<()> {
    let args = Args::parse();
    if args.sessions || args.selection.is_some() {
        let value = match args.selection {
            Some(id) => session::query(id, args.context)?,
            None => serde_json::Value::Array(session::sessions()?),
        };
        writeln!(io::stdout().lock(), "{value}")?;
        return Ok(());
    }
    let path = args.file.unwrap();
    let stdin = path.as_os_str() == "-";
    let input_tty = io::stdin().is_terminal();
    let output_tty = io::stdout().is_terminal();
    if args.watch {
        anyhow::ensure!(
            !stdin && input_tty && output_tty,
            "--watch requires a file and a terminal"
        );
        if !args.html {
            ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))?;
            return tty::finish(preview::watch(&path.canonicalize()?, None));
        }
    }
    let detached = args.browser_root.is_some();
    let (path, root, text) = if stdin || detached {
        let root = if let Some(root) = args.browser_root {
            anyhow::ensure!(
                root.is_absolute() && (stdin || path.starts_with(&root)),
                "Invalid browser root"
            );
            root
        } else {
            env::current_dir()?
        };
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        (path, root, text)
    } else {
        let text = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let path = path.canonicalize()?;
        let base = path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_owned();
        (path, base, text)
    };
    let images = match args.images {
        Images::Off => false,
        Images::Kitty => true,
        Images::Auto => args.html || output_tty && kitty_terminal(),
    };
    let progress = !stdin && !args.no_progress;
    if args.html && !args.no_open && !args.watch {
        let (url, _waiter) = web::launch(&path, &root, &text, images, progress)?;
        writeln!(io::stdout(), "{url}")?;
        web::open_browser(&url).context("could not open browser")?;
        return Ok(());
    }
    let mut state = Session::new(
        Index::build(text, 64),
        path,
        root,
        if args.html { "html" } else { "terminal" },
    );
    let mut cfg = pager::measure(output_tty && !args.no_style, images);
    if !args.html && (args.plain || stdin || !output_tty || !input_tty) {
        if !output_tty {
            cfg.width = layout::Config::UNBOUNDED_WIDTH;
        }
        layout::print(&state, cfg)?;
        return Ok(());
    }
    if progress {
        state.progress = progress::Store::from_env();
    }
    let state = Arc::new(state);
    ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))?;
    let _socket = session::publish(&state)
        .inspect_err(|e| {
            let _ = writeln!(io::stderr(), "mdr: selection socket unavailable: {e}");
        })
        .ok();
    if !args.html {
        return tty::finish(pager::run(
            &state,
            cfg,
            !args.no_mouse,
            !matches!(args.images, Images::Off),
        ));
    }

    let tabs = detached.then(|| Arc::new(web::Tabs::new()));
    let url = web::start(state.clone(), images, tabs.clone())?;
    if args.watch {
        if let Err(e) = web::open_browser(&url) {
            let _ = writeln!(io::stderr(), "mdr: {e}");
        }
        return tty::finish(preview::watch(&state.path, Some(&state.sid)));
    }
    writeln!(io::stdout(), "{url}")?;
    io::stdout().flush()?;
    // A PTY is not necessarily our controlling terminal, so closing the
    // window need not send SIGHUP. Leave headless and piped services alone.
    while !STOP.load(Ordering::Relaxed)
        && tabs.as_ref().is_none_or(|tabs| !tabs.expired())
        && (!input_tty || io::stdin().is_terminal())
        && (!output_tty || io::stdout().is_terminal())
    {
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
fn main() {
    if let Err(err) = run()
        && !err
            .downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
    {
        let _ = writeln!(io::stderr(), "mdr: {err:#}");
        std::process::exit(1)
    }
}
