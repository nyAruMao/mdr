//! A last-read location for each canonical file. Keep state outside the book
//! and avoid retaining its path, text, browser URL or selection.
use crate::{document::Index, layout::Location, links::Document, session};
use serde::{Deserialize, Serialize};
use siphasher::{sip, sip128};
use std::{
    cmp::Reverse,
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

fn fingerprint(doc: &Index, block: usize) -> u64 {
    sip::SipHasher24::new().hash(doc.raw(block).as_bytes())
}

#[derive(Serialize, Deserialize)]
struct Record {
    version: u8,
    updated_us: u64,
    location: Location,
    content: u64,
    heading: Option<(u64, usize)>,
    previous: Option<u64>,
    next: Option<u64>,
}

impl Record {
    fn new(doc: &Index, location: Location, updated_us: u64) -> Self {
        let block = location.block;
        Self {
            version: 1,
            updated_us,
            location,
            content: fingerprint(doc, block),
            heading: doc.section(block).map(|i| {
                let h = doc.headings[i].0;
                (fingerprint(doc, h), block - h)
            }),
            previous: block.checked_sub(1).map(|i| fingerprint(doc, i)),
            next: (block + 1 < doc.len()).then(|| fingerprint(doc, block + 1)),
        }
    }

    fn locate(&self, doc: &Index) -> Option<Location> {
        if doc.len() == 0 {
            return None;
        }
        let old = self.location.block;
        let context = |i: usize| {
            let before = i > 0 && self.previous.is_some_and(|v| fingerprint(doc, i - 1) == v);
            let after =
                i + 1 < doc.len() && self.next.is_some_and(|v| fingerprint(doc, i + 1) == v);
            usize::from(before) + usize::from(after)
        };
        if old < doc.len()
            && fingerprint(doc, old) == self.content
            && self.heading.is_none_or(|(key, offset)| {
                doc.section(old).is_some_and(|i| {
                    let h = doc.headings[i].0;
                    old - h == offset && fingerprint(doc, h) == key
                })
            })
            && context(old)
                == usize::from(self.previous.is_some()) + usize::from(self.next.is_some())
        {
            return Some(self.location);
        }

        // A source edit may have inserted chapters or duplicated paragraphs.
        // Prefer the same neighbours and section, then the closest match.
        let section = self.heading.and_then(|(key, delta)| {
            let i = doc
                .headings
                .iter()
                .enumerate()
                .filter(|(_, h)| fingerprint(doc, h.0) == key)
                .min_by_key(|(_, h)| h.0.saturating_add(delta).abs_diff(old))?
                .0;
            let start = doc.headings[i].0;
            let end = doc.headings.get(i + 1).map_or(doc.len(), |h| h.0);
            Some((start..end, start.saturating_add(delta).min(end - 1)))
        });
        let expected = section.as_ref().map_or(old, |(_, i)| *i);
        if let Some(block) = (0..doc.len())
            .filter(|&i| fingerprint(doc, i) == self.content)
            .max_by_key(|&i| {
                (
                    context(i),
                    section.as_ref().is_some_and(|(r, _)| r.contains(&i)),
                    Reverse(i.abs_diff(expected)),
                )
            })
        {
            let mut location = self.location;
            location.block = block;
            return Some(location);
        }
        // If the paragraph itself changed, its old column is meaningless.
        // Both neighbours can still identify it after a simultaneous move.
        if self.previous.is_some()
            && self.next.is_some()
            && let Some(block) = (1..doc.len().saturating_sub(1))
                .filter(|&i| context(i) == 2)
                .min_by_key(|i| i.abs_diff(expected))
        {
            return Some(Location::new(block, 0.));
        }
        // An unrelated book at the same path should start at the beginning.
        if section.is_some() || (old < doc.len() && context(old) > 0) {
            return Some(Location::new(expected, 0.));
        }
        None
    }
}

#[derive(Clone)]
pub struct Store(PathBuf);

impl Store {
    pub fn from_env() -> Option<Self> {
        let absolute = |var| {
            env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let root = absolute("XDG_STATE_HOME")
            .or_else(|| absolute("HOME").map(|h| h.join(".local/state")))?;
        Some(Self(root.join("mdr/progress")))
    }

    fn path(&self, file: &Document) -> PathBuf {
        let key = sip128::SipHasher24::new()
            .hash(file.path.as_os_str().as_bytes())
            .as_u128();
        self.0.join(format!("{key:032x}.json"))
    }

    fn read(path: &Path) -> Option<Record> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > 4096 {
            return None;
        }
        let record: Record = serde_json::from_reader(file.take(4096)).ok()?;
        (record.version == 1 && record.updated_us <= now_us() && record.location.valid_offsets())
            .then_some(record)
    }

    pub fn load(&self, file: &Document) -> Option<Location> {
        Self::read(&self.path(file))?.locate(&file.doc)
    }

    pub fn save(&self, file: &Document, location: Location, updated_us: u64) -> io::Result<()> {
        if location.block >= file.doc.len() || !location.valid_offsets() {
            return Ok(());
        }
        let record = Record::new(&file.doc, location, updated_us.min(now_us()));
        let path = self.path(file);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)?;
        let directory = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&self.0)?;
        // Serialize the timestamp check and rename across tabs and processes.
        // A late pagehide or closing an idle terminal must not roll back a book.
        directory.lock()?;
        if Self::read(&path).is_some_and(|old| old.updated_us >= record.updated_us) {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&record)?;
        let temp = self.0.join(format!(".{}.tmp", session::random(12)));
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        let result = out.write_all(&bytes).and_then(|()| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn index(text: &str) -> Index {
        Index::build(text.into(), 64)
    }

    #[test]
    fn resume_uses_context_after_edits_and_skips_unrelated_documents() {
        let chapter = "# Main\n\nleft\n\ntarget\n\nright\n\n# End\n";
        let original = index(chapter);
        let record = Record::new(&original, Location::new(2, 0.625), 1);
        let inserted = index(&format!("# Other\n\nleft\n\ntarget\n\nright\n\n{chapter}"));
        let moved = record.locate(&inserted).unwrap();
        assert_eq!(moved.block, 6);
        assert_eq!(moved.fraction, 0.625);
        let shorter = index("# Main\n\nchanged text\n\n# End\n");
        let changed = record.locate(&shorter).unwrap();
        assert_eq!((changed.block, changed.fraction), (1, 0.));
        assert!(record.locate(&index("# New\n\nelsewhere")).is_none());
        assert!(record.locate(&index("")).is_none());
    }

    #[test]
    fn resume_tracks_duplicate_paragraphs_and_reordered_chapters() {
        let doc = index("preface\n\n# Two\n\nsame\n\nunique\n\nsame\n\nlast");
        let rec = Record::new(&doc, Location::new(4, 0.), 1);
        let updated = index("# Two\n\nsame\n\nunique\n\nsame\n\nlast\n\n# One\n\nsame");
        assert_eq!(rec.locate(&updated).unwrap().block, 3);
        let no_headings = index("first\n\nsecond\n\nthird");
        let rec = Record::new(&no_headings, Location::new(1, 0.2), 2);
        let reordered = index("intro\n\nfirst\n\nsecond\n\nthird");
        assert_eq!(rec.locate(&reordered).unwrap().block, 2);
        let edited = index("intro\n\nfirst\n\nnew wording\n\nthird");
        let updated = rec.locate(&edited).unwrap();
        assert_eq!((updated.block, updated.fraction), (2, 0.));
    }

    #[test]
    fn private_per_file_state_ignores_late_saves_and_bad_records() {
        let store = Store(env::temp_dir().join(format!("mdr-state-{}", session::random(12))));
        let make = |path: &str| Document {
            number: 0,
            path: path.into(),
            base: ".".into(),
            doc: index("# Private\n\nConfidential\n\nLast"),
        };
        let book = make("/one/secret.md");
        let other = make("/two/secret.md");
        assert!(store.load(&book).is_none());
        assert!(!store.0.exists());
        store.save(&book, Location::new(1, 0.5), 2).unwrap();
        store.save(&book, Location::new(0, 0.), 1).unwrap();
        assert_eq!(store.load(&book).unwrap().block, 1);
        assert!(store.load(&other).is_none());
        let path = store.path(&book);
        let bytes = fs::read_to_string(&path).unwrap();
        assert!(
            !["Private", "Confidential", "secret.md"]
                .iter()
                .any(|s| bytes.contains(s))
        );
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        assert_eq!(
            fs::metadata(&store.0).unwrap().permissions().mode() & 0o077,
            0
        );
        assert_eq!(fs::read_dir(&store.0).unwrap().count(), 1);
        for malformed in [
            "{",
            &"x".repeat(4097),
            &bytes.replace("\"version\":1", "\"version\":9"),
        ] {
            fs::write(&path, malformed).unwrap();
            assert!(store.load(&book).is_none());
        }
        store.save(&book, Location::new(2, 0.), 3).unwrap();
        assert_eq!(store.load(&book).unwrap().block, 2);
        fs::remove_dir_all(&store.0).unwrap();
    }
}
