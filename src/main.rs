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
    /// Open a local HTML reader
    #[arg(long, group = "mode")]
    html: bool,
    /// Monitor selections for this document in a separate terminal
    #[arg(long, conflicts_with_all=["sessions","selection","plain","no_open"])]
    watch: bool,
    /// Print the local URL without opening a browser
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
    if args.watch {
        anyhow::ensure!(
            !stdin && io::stdin().is_terminal() && io::stdout().is_terminal(),
            "--watch requires a file and a terminal"
        );
        if !args.html {
            ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))?;
            return preview::watch(&path.canonicalize()?, None);
        }
    }
    let (path, base, text) = if stdin {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        (path, env::current_dir()?, text)
    } else {
        let text = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let path = path.canonicalize()?;
        let base = path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_owned();
        (path, base, text)
    };
    let tty = io::stdout().is_terminal();
    let images = match args.images {
        Images::Off => false,
        Images::Kitty => true,
        Images::Auto => args.html || tty && kitty_terminal(),
    };
    let mut state = Session::new(
        Index::build(text, 64),
        path,
        base,
        if args.html { "html" } else { "terminal" },
    );
    let mut cfg = pager::measure(tty && !args.no_style, images);
    if !args.html && (args.plain || stdin || !tty || !io::stdin().is_terminal()) {
        if !tty {
            cfg.width = layout::Config::UNBOUNDED_WIDTH;
        }
        layout::print(&state, cfg)?;
        return Ok(());
    }
    if !stdin && !args.no_progress {
        state.progress = progress::Store::from_env();
    }
    let state = Arc::new(state);
    ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))?;
    let _socket = session::publish(&state)
        .map_err(|e| eprintln!("mdr: selection socket unavailable: {e}"))
        .ok();
    if args.html {
        web::serve(state, images, !args.no_open)
    } else {
        pager::run(
            &state,
            cfg,
            !args.no_mouse,
            !matches!(args.images, Images::Off),
        )?;
        Ok(())
    }
}
fn main() {
    if let Err(err) = run()
        && !err
            .downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
    {
        eprintln!("mdr: {err:#}");
        std::process::exit(1)
    }
}
