//! Clipboard text follows the selected cells, except for complete formulas
//! and images. A live selection still exposes the reader's original text.
use super::{Point, Row, Selection};
use crate::document::Index;
use std::{
    collections::HashSet,
    hash::{Hash, Hasher},
    sync::Arc,
};

struct Source {
    raw: String,
    // Some("") is an image without a description, never a file name.
    alt: Option<String>,
}

// The same TeX can occur twice, even side by side. Compare occurrences,
// not their contents, and preserve that identity when splitting a run.
#[derive(Clone)]
pub(super) struct Literal(Arc<Source>);
impl PartialEq for Literal {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Literal {}
impl Hash for Literal {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::ptr::hash(Arc::as_ptr(&self.0), state);
    }
}
impl Literal {
    pub(super) fn formula(raw: &str) -> Self {
        Self(Arc::new(Source {
            raw: raw.to_owned(),
            alt: None,
        }))
    }
    pub(super) fn image(alt: &str, src: &str) -> Self {
        Self(Arc::new(Source {
            raw: format!("![{alt}]({src})"),
            alt: Some(alt.to_owned()),
        }))
    }
    pub(super) fn raw(&self) -> &str {
        &self.0.raw
    }
    pub(super) fn clipboard(&self) -> &str {
        self.0.alt.as_deref().unwrap_or(self.raw())
    }
}

impl Selection {
    // Only the two boundary blocks need screen coordinates. Reuse the
    // pager's layout, including the current font sizes and image geometry.
    pub fn copy_edge(&self, doc: &Index, block: usize, rows: &[Row]) -> String {
        let bounds = |row| self.bounds(Point { block, row, col: 0 });
        if matches!(doc.blocks[block].0, "table" | "fence" | "code_block")
            && bounds(0).is_some_and(|(lo, _)| lo == 0)
            && bounds(rows.len() - 1)
                .is_some_and(|(_, hi)| hi >= rows.last().unwrap().snap(usize::MAX))
        {
            return doc.clipboard_text(block);
        }

        // A cropped formula has an unselected glyph somewhere, possibly
        // on a different row. Ignore alignment padding on stacked fractions.
        let mut partial = HashSet::new();
        for (row, line) in rows.iter().enumerate() {
            let selected = bounds(row);
            if selected == Some((0, usize::MAX))
                || line.runs.iter().all(|r| r.style.object.is_none())
            {
                continue;
            }
            for (col, g, style) in line.content_cells() {
                if let Some(obj) = &style.object
                    && obj.0.alt.is_none()
                    && selected.is_none_or(|(lo, hi)| !(lo..=hi).contains(&col))
                    && !g.trim().is_empty()
                {
                    partial.insert(obj);
                }
            }
        }

        let mut text = String::new();
        let mut seen = HashSet::new();
        for (row, line) in rows.iter().enumerate() {
            let Some((lo, hi)) = bounds(row) else {
                continue;
            };
            let mut content = String::new();
            let mut continuation = false;
            if let Some(obj) = &line.literal {
                // A rasterized formula or illustration has no text cells.
                if seen.insert(obj) {
                    content.push_str(obj.clipboard());
                }
            } else {
                for (col, g, style) in line.content_cells() {
                    if !(lo..=hi).contains(&col) {
                        continue;
                    }
                    if let Some(obj) = &style.object
                        && !partial.contains(obj)
                    {
                        if seen.insert(obj) {
                            content.push_str(obj.clipboard());
                        } else if content.is_empty() {
                            continuation = true;
                        }
                    } else {
                        content.push_str(g);
                    }
                }
            }
            // Do not add blank lines for successive image rows, empty alt
            // text, or the denominator of an already emitted TeX formula.
            if content.is_empty() && (line.literal.is_some() || !line.runs.is_empty()) {
                continue;
            }
            if !continuation || !line.soft {
                self.row_prefix(&mut text, block, rows, row);
            }
            text.push_str(&content);
        }
        text
    }
}
