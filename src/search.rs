//! Literal search over the text common to both readers. Count matches by block
//! so even a one-letter query never retains a string or range for every hit.
use crate::document::Index;
use regex::{Regex, RegexBuilder};
use serde::Serialize;
use std::{borrow::Cow, ops::Range, sync::Arc};

pub const MAX_QUERY: usize = 512;

pub struct Search {
    pub query: String,
    pattern: Regex,
    // (block ID, cumulative number of hits through this block)
    blocks: Vec<(usize, usize)>,
}

// Positions count non-whitespace Unicode scalars. The two views insert or
// drop different amounts of whitespace for wraps, tabs and table padding.
// Matching itself still distinguishes "a b" from "ab".
#[derive(Debug, PartialEq, Serialize)]
pub struct Hit {
    pub index: usize,
    pub total: usize,
    pub block: usize,
    pub start: usize,
    pub end: usize,
}

pub fn length(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

fn text(doc: &Index, block: usize) -> Cow<'_, str> {
    let raw = doc.raw(block);
    // Avoid allocating Markdown events for the common plain paragraph.
    if doc.blocks[block].0 == "paragraph"
        && !raw.contains(['*', '_', '~', '`', '[', '<', '&', '\\', '$', '{'])
    {
        Cow::Borrowed(raw)
    } else {
        Cow::Owned(doc.clipboard_text(block))
    }
}

impl Search {
    pub fn new(doc: &Index, query: &str) -> Option<Arc<Self>> {
        let query = query.trim();
        if query.is_empty() || query.len() > MAX_QUERY || query.chars().any(char::is_control) {
            return None;
        }
        if let Some(cached) = doc.search.lock().unwrap().as_ref()
            && cached.query == query
        {
            return Some(cached.clone());
        }
        let literal = query
            .split_whitespace()
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join(r"\s+");
        let pattern = RegexBuilder::new(&literal)
            .case_insensitive(true)
            .build()
            .ok()?;
        let mut blocks = Vec::new();
        let mut total = 0;
        for i in 0..doc.len() {
            let n = pattern.find_iter(&text(doc, i)).count();
            if n > 0 {
                total += n;
                blocks.push((i, total));
            }
        }
        let result = Arc::new(Self {
            query: query.to_owned(),
            pattern,
            blocks,
        });
        *doc.search.lock().unwrap() = Some(result.clone());
        Some(result)
    }

    pub fn total(&self) -> usize {
        self.blocks.last().map_or(0, |&(_, end)| end)
    }

    fn before(&self, block: usize) -> usize {
        let n = self.blocks.partition_point(|&(i, _)| i < block);
        self.blocks[..n].last().map_or(0, |&(_, end)| end)
    }

    pub fn in_block(&self, block: usize) -> Range<usize> {
        self.before(block)..self.before(block.saturating_add(1))
    }

    pub fn preceding(&self, doc: &Index, block: usize, position: usize) -> usize {
        let mut count = self.before(block);
        if position == 0 || block >= doc.len() {
            return count;
        }
        let text = text(doc, block);
        let byte = text
            .char_indices()
            .filter(|(_, c)| !c.is_whitespace())
            .nth(position)
            .map_or(text.len(), |(byte, _)| byte);
        count += self
            .pattern
            .find_iter(&text)
            .take_while(|m| m.start() < byte)
            .count();
        count
    }

    pub fn step(&self, index: usize, backwards: bool) -> usize {
        if backwards {
            index
                .checked_sub(1)
                .unwrap_or_else(|| self.total().saturating_sub(1))
        } else if index + 1 < self.total() {
            index + 1
        } else {
            0
        }
    }

    // 'boundary' is the count preceding the cursor, or through the cursor
    // for a reverse search. Both edges wrap.
    pub fn index_at(&self, boundary: usize, backwards: bool) -> usize {
        if backwards {
            self.step(boundary, true)
        } else if boundary < self.total() {
            boundary
        } else {
            0
        }
    }

    pub fn hit(&self, doc: &Index, index: usize) -> Option<Hit> {
        let n = self.blocks.partition_point(|&(_, end)| end <= index);
        let &(block, _) = self.blocks.get(n)?;
        let before = self.blocks[..n].last().map_or(0, |&(_, end)| end);
        let text = text(doc, block);
        let found = self.pattern.find_iter(&text).nth(index - before)?;
        let start = length(&text[..found.start()]);
        Some(Hit {
            index,
            total: self.total(),
            block,
            start,
            end: start + length(found.as_str()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_text_with_markup_unicode_and_objects() {
        let doc = Index::build(
            "# 前言\n\nA **新**书\n[link](secret)\n\n![封面](hidden.png) $x^2$\n\n`a+b` A+B aab"
                .into(),
            1,
        );
        let search = Search::new(&doc, "新书 link").unwrap();
        assert_eq!(
            search.hit(&doc, 0),
            Some(Hit {
                index: 0,
                total: 1,
                block: 1,
                start: 1,
                end: 7
            })
        );
        for (q, count) in [
            ("secret", 0),
            ("hidden", 0),
            ("封面", 1),
            ("x^2", 1),
            ("a+b", 2),
            ("新书link", 0),
        ] {
            assert_eq!(Search::new(&doc, q).unwrap().total(), count, "{q}");
        }
        assert!(Search::new(&doc, "  ").is_none());
        assert!(Search::new(&doc, &"a".repeat(MAX_QUERY + 1)).is_none());
    }

    #[test]
    fn sparse_results_wrap_in_both_directions() {
        let doc = Index::build(format!("no\n\nA a\n\n{}a", "中\n\n".repeat(1024)), 3);
        let s = Search::new(&doc, "a").unwrap();
        assert!(Arc::ptr_eq(&s, &Search::new(&doc, "a").unwrap()));
        assert_eq!(s.in_block(0), 0..0);
        assert_eq!(s.in_block(1), 0..2);
        assert_eq!(s.in_block(100), 2..2);
        assert_eq!(s.hit(&doc, 1).unwrap().start, 1);
        assert_eq!(s.hit(&doc, 2).unwrap().block, 1026);
        assert_eq!(s.step(0, true), 2);
        assert_eq!(s.step(2, false), 0);
        assert!(s.hit(&doc, 3).is_none());
    }
}
