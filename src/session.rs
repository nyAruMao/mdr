//! One atomic, versioned range per reader. Reading text never holds the UI lock.
use crate::{
    document::Index,
    layout::Selection,
    links::{Document, Library},
    web::{self, BrowserRange},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub fn random(n: usize) -> String {
    let mut bytes = vec![0; n];
    getrandom::fill(&mut bytes).expect("OS randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
#[derive(Clone, PartialEq)]
pub enum Span {
    Terminal(Selection),
    Web(BrowserRange),
}
struct Live {
    active: Arc<Document>,
    sequence: Option<u64>,
    revision: u64,
    range: Option<Span>,
}
#[derive(Clone)]
pub struct Session {
    file: Arc<Document>,
    pub library: Arc<Library>,
    pub progress: Option<crate::progress::Store>,
    pub sid: String,
    pub view: &'static str,
    live: Arc<Mutex<Live>>,
}

impl std::ops::Deref for Session {
    type Target = Document;
    fn deref(&self) -> &Document {
        &self.file
    }
}

impl Session {
    pub fn new(doc: Index, path: PathBuf, base: PathBuf, view: &'static str) -> Self {
        Self::view(Arc::new(Library::new(doc, path, base)), view, None)
    }
    pub fn view(
        library: Arc<Library>,
        view: &'static str,
        progress: Option<crate::progress::Store>,
    ) -> Self {
        let file = library.first.clone();
        let live = Live {
            active: file.clone(),
            sequence: None,
            revision: 0,
            range: None,
        };
        Self {
            file,
            library,
            progress,
            sid: random(6),
            view,
            live: Arc::new(Mutex::new(live)),
        }
    }
    pub fn document(&self, number: usize) -> Result<Self> {
        Ok(Self {
            file: self.library.open(number)?,
            ..self.clone()
        })
    }
    fn id(&self, l: &Live) -> Option<String> {
        l.range
            .as_ref()
            .map(|_| format!("{}:{}", self.sid, l.revision))
    }
    pub fn update(&self, range: Option<Span>, sequence: Option<u64>) -> Option<String> {
        let mut live = self.live.lock().unwrap();
        if sequence.is_some() {
            if live.sequence >= sequence {
                return None;
            }
            live.sequence = sequence;
        }
        if live.range != range || !Arc::ptr_eq(&self.file, &live.active) {
            live.active = self.file.clone();
            live.revision += 1;
            live.range = range;
        }
        self.id(&live)
    }
    fn status(&self) -> Value {
        let live = self.live.lock().unwrap();
        json!({"session_id":self.sid,"selection_id":self.id(&live),"document":live.active.path,"view":self.view})
    }
    pub fn read(&self, requested: Option<&str>, context: bool) -> Option<Value> {
        let (id, range, active) = {
            let live = self.live.lock().unwrap();
            let id = self.id(&live)?;
            if requested.is_some_and(|s| s != self.sid && s != id) {
                return None;
            }
            (
                id,
                live.range.clone()?,
                Self {
                    file: live.active.clone(),
                    ..self.clone()
                },
            )
        };
        let (text, first, last) = match range {
            Span::Terminal(sel) => sel.extract(&active)?,
            Span::Web(sel) => web::extract(&active.doc, sel)?,
        };
        let start = active.doc.blocks[first].1;
        let stop = active.doc.blocks[last].2;
        let mut result = json!({"session_id":self.sid,"selection_id":id,"document":active.path,
            "view":self.view,"first_block":first,"last_block":last,"start_line":start+1,"end_line":stop});
        result["text"] = Value::String(text);
        if context {
            result["markdown"] = Value::String(active.doc.source(start, stop).into());
        }
        (self.id(&self.live.lock().unwrap()).as_ref() == Some(&id)).then_some(result)
    }
}

fn directory() -> Result<PathBuf> {
    // SAFETY: getuid has no arguments or preconditions.
    let uid = unsafe { libc::getuid() };
    let path = env::var_os("XDG_RUNTIME_DIR")
        .filter(|p| !p.is_empty())
        .map(|p| PathBuf::from(p).join("mdr"))
        .unwrap_or_else(|| env::temp_dir().join(format!("mdr-{uid}")));
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0,
        "Expected a private runtime directory: {}",
        path.display()
    );
    Ok(path)
}
fn serve(state: &Session, mut stream: UnixStream) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut input = String::new();
    BufReader::new((&stream).take(128)).read_line(&mut input)?;
    let value = match input.trim().split_once(' ') {
        Some((op @ ("read" | "context"), id)) => {
            state.read(Some(id), op == "context").unwrap_or(Value::Null)
        }
        _ if input.trim() == "status" => state.status(),
        _ => Value::Null,
    };
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)?;
    Ok(())
}

pub struct Publisher(PathBuf);
impl Drop for Publisher {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
pub fn publish(state: &Arc<Session>) -> Result<Publisher> {
    let path = directory()?.join(format!("{}.sock", state.sid));
    let socket = UnixListener::bind(&path)?;
    let guard = Publisher(path);
    for _ in 0..3 {
        let sock = socket.try_clone()?;
        let state = Arc::clone(state);
        thread::spawn(move || {
            for stream in sock.incoming().flatten() {
                let _ = serve(&state, stream);
            }
        });
    }
    Ok(guard)
}
fn request(path: &Path, query: &str) -> Result<Value> {
    let mut conn = match UnixStream::connect(path) {
        Ok(c) => c,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::ConnectionReset
            ) =>
        {
            return Ok(Value::Null);
        }
        Err(e) => return Err(e.into()),
    };
    conn.set_read_timeout(Some(Duration::from_secs(if query == "status" {
        2
    } else {
        60
    })))?;
    writeln!(conn, "{query}")?;
    let mut buf = Vec::new();
    BufReader::new(conn).read_until(b'\n', &mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}
pub fn sessions() -> Result<Vec<Value>> {
    let mut paths = fs::read_dir(directory()?)?
        .filter_map(|p| p.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|s| s == "sock"))
        .collect::<Vec<_>>();
    paths.sort();
    let mut list = vec![];
    for p in paths {
        let status = request(&p, "status")?;
        if !status.is_null() {
            list.push(status)
        }
    }
    Ok(list)
}
pub fn query(mut id: String, context: bool) -> Result<Value> {
    if id.is_empty() {
        let list = sessions()?;
        match list.len() {
            0 => return Ok(Value::Null),
            1 => id = list[0]["session_id"].as_str().unwrap_or_default().into(),
            _ => bail!("Multiple readers open. Use --sessions and specify an ID."),
        }
    }
    let (sid, rev) = id
        .split_once(':')
        .map_or((id.as_str(), None), |(s, r)| (s, Some(r)));
    ensure!(
        sid.len() == 12
            && sid
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && rev.is_none_or(|s| !s.starts_with('0')
                && !s.is_empty()
                && s.bytes().all(|b| b.is_ascii_digit())),
        "Invalid reader or selection ID"
    );
    let op = if context { "context" } else { "read" };
    request(
        &directory()?.join(format!("{sid}.sock")),
        &format!("{op} {id}"),
    )
}
