//! Navigation only exposes Markdown files reached by a document link.
//! Browser requests contain an index into this list, never a filesystem path.
use crate::document::Index;
use anyhow::{Context, Result, ensure};
use lru::LruCache;
use percent_encoding::percent_decode_str;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub fn external(href: &str) -> bool {
    ["https://", "http://", "mailto:"].iter().any(|prefix| {
        href.get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    })
}

fn markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

pub fn relative(href: &str) -> Option<PathBuf> {
    let path = href.split(['#', '?']).next()?;
    if path.is_empty() || path.contains(':') {
        return None;
    }
    let decoded = percent_decode_str(path).decode_utf8().ok()?;
    let path = Path::new(decoded.as_ref());
    (path.is_relative() && markdown(path)).then(|| path.to_owned())
}

pub struct Document {
    pub number: usize,
    pub doc: Index,
    pub path: PathBuf,
    pub base: PathBuf,
}

struct Files {
    ids: HashMap<PathBuf, usize>,
    paths: Vec<PathBuf>,
    opened: LruCache<usize, Arc<Document>>,
}

pub struct Library {
    pub first: Arc<Document>,
    pub root: PathBuf,
    files: Mutex<Files>,
}

impl Library {
    pub fn new(doc: Index, path: PathBuf, root: PathBuf) -> Self {
        // A detached reader can start on a nested book. Resolve its links
        // relative to that book while retaining the original library boundary.
        let base = if path.is_absolute() {
            path.parent().unwrap_or(&root).to_owned()
        } else {
            root.clone()
        };
        let files = Files {
            ids: HashMap::from([(path.clone(), 0)]),
            paths: vec![path.clone()],
            opened: LruCache::new(3.try_into().unwrap()),
        };
        Self {
            root,
            first: Arc::new(Document {
                number: 0,
                doc,
                path,
                base,
            }),
            files: Mutex::new(files),
        }
    }

    pub fn register(&self, from: &Document, href: &str) -> Option<usize> {
        let path = from.base.join(relative(href)?).canonicalize().ok()?;
        if !path.starts_with(&self.root) || !markdown(&path) || !path.is_file() {
            return None;
        }
        let mut files = self.files.lock().unwrap();
        if let Some(id) = files.ids.get(&path) {
            return Some(*id);
        }
        let id = files.paths.len();
        files.paths.push(path.clone());
        files.ids.insert(path, id);
        Some(id)
    }

    pub fn open(&self, number: usize) -> Result<Arc<Document>> {
        if number == 0 {
            return Ok(self.first.clone());
        }
        let mut files = self.files.lock().unwrap();
        if let Some(file) = files.opened.get(&number) {
            return Ok(file.clone());
        }
        let path = files.paths.get(number).context("Unknown document")?.clone();
        ensure!(
            path.canonicalize()? == path && path.is_file(),
            "Document moved"
        );
        let doc = Index::build(fs::read_to_string(&path)?, 64);
        let base = path
            .parent()
            .context("Missing parent directory")?
            .to_owned();
        let file = Arc::new(Document {
            number,
            doc,
            path,
            base,
        });
        files.opened.put(number, file.clone());
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_readmes_share_an_index_only_after_opening() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let book = Library::new(
            Index::build(include_str!("../README.md").into(), 64),
            base.join("README.md"),
            base,
        );
        let en = book
            .register(&book.first, "./README.en.md#install")
            .unwrap();
        assert_eq!(book.register(&book.first, "README%2Een.md"), Some(en));
        assert!(book.files.lock().unwrap().opened.is_empty());
        let english = book.open(en).unwrap();
        assert!(english.doc.resolve("#install").is_some());
        assert!(Arc::ptr_eq(&english, &book.open(en).unwrap()));
        assert_eq!(book.register(&english, "README.md#安装"), Some(0));
        assert!(book.first.doc.resolve("#安装").is_some());
        assert!(book.open(usize::MAX).is_err());
    }

    #[test]
    fn markdown_links_are_relative_paths() {
        for value in [
            "https://example.org/a.md",
            "file:///tmp/x.md",
            "/etc/a.md",
            "%2Ftmp/a.md",
            "#here",
            "test.txt",
            "//host/a.md",
        ] {
            assert!(relative(value).is_none(), "{value}");
        }
        assert_eq!(
            relative("docs/Hello%20World.MARKDOWN?v=1#test").unwrap(),
            Path::new("docs/Hello World.MARKDOWN")
        );
    }
}
