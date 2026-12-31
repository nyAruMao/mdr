//! Source offsets, structural parsing and selection identity shared by both views.
use percent_encoding::percent_decode_str;
use pulldown_cmark::{BrokenLink, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;

type Heading = (usize, String, String);

type Block = (&'static str, usize, usize);

pub struct Index {
    text: String,
    lines: Vec<usize>,
    pub blocks: Vec<Block>,
    pub starts: Vec<usize>,
    pub headings: Vec<Heading>,
    pub anchors: HashMap<String, usize>,
    references: HashMap<String, (String, String)>,
}

// An illustration without alt text contributes no text or blank paragraph.
pub fn append_block(out: &mut String, part: &str) {
    if !part.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(part);
    }
}

fn slug(title: &str) -> String {
    let mut id = String::new();
    let mut space = false;
    for ch in title.chars() {
        if ch.is_whitespace() {
            space = !id.is_empty();
        } else if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            if space {
                id.push('-');
                space = false;
            }
            id.extend(ch.to_lowercase());
        }
    }
    if id.is_empty() { "section".into() } else { id }
}

fn line_at(lines: &[usize], byte: usize) -> usize {
    lines.partition_point(|&p| p <= byte).saturating_sub(1)
}

// The reader's display delimiters interrupt paragraphs, including when no
// empty lines surround them. Use temporary ATX breaks of identical byte length
// in the structural pass. Source slices always come from the untouched input.
fn display_blocks(
    src: &str,
    lines: &[usize],
    options: Options,
) -> (Option<String>, HashMap<usize, usize>) {
    let mut spans = HashMap::new();
    if !src.contains("$$") && !src.contains("\\[") {
        return (None, spans);
    }
    let mut masked = None;
    let mut next = 0;
    let mut depth = 0;
    let mut candidates = Vec::new();
    let mut protected = Vec::new();
    for (event, range) in Parser::new_ext(src, options).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                depth += 1;
                match tag {
                    Tag::CodeBlock(_) | Tag::HtmlBlock => protected.push(range),
                    Tag::Paragraph | Tag::Heading { .. } if depth == 1 => {
                        let text = &src[range.clone()];
                        if text.contains("$$") || text.contains("\\[") {
                            candidates.push(range);
                        }
                    }
                    _ => {}
                }
            }
            Event::Code(_) => protected.push(range),
            Event::InlineHtml(s) if s.contains('\n') => protected.push(range),
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    // A formula can include lines that Markdown sees as lists or underlines.
    // Never pair it with delimiters inside code or HTML, even across blocks.
    for range in candidates {
        let first = line_at(lines, range.start);
        let last = line_at(lines, range.end.saturating_sub(1));
        for i in first..=last {
            if i < next {
                continue;
            }
            let line = &src[lines[i]..lines.get(i + 1).copied().unwrap_or(src.len())];
            let trimmed = line.trim_start_matches(' ');
            if line.len() - trimmed.len() > 3 {
                continue;
            }
            let close = if trimmed.starts_with("$$") {
                "$$"
            } else if trimmed.starts_with("\\[") {
                "\\]"
            } else {
                continue;
            };
            let boundary = protected.get(protected.partition_point(|r| r.end <= lines[i]));
            for j in i..lines.len() {
                let stop = lines.get(j + 1).copied().unwrap_or(src.len());
                if boundary.is_some_and(|r| r.start < stop) {
                    break;
                }
                let row = if j == i {
                    &trimmed[2..]
                } else {
                    &src[lines[j]..stop]
                };
                if j > i && row.trim().is_empty() {
                    break;
                }
                if let Some(pos) = row.find(close) {
                    if pos + 2 == row.trim_end().len() {
                        let bytes = masked.get_or_insert_with(|| src.as_bytes().to_vec());
                        for byte in &mut bytes[lines[i]..stop] {
                            if *byte != b'\n' {
                                *byte = b' ';
                            }
                        }
                        bytes[lines[i]] = b'#';
                        spans.insert(i, j + 1);
                        next = j + 1;
                    }
                    break;
                }
            }
        }
    }
    (
        masked.map(|b| String::from_utf8(b).expect("replaced complete lines")),
        spans,
    )
}

impl Index {
    pub fn build(text: String, size: usize) -> Self {
        let text = if text.contains('\r') {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text
        };
        let lines: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
        let (masked, math) = display_blocks(&text, &lines, options);
        let parser = Parser::new_ext(masked.as_deref().unwrap_or(&text), options);
        let references = parser
            .reference_definitions()
            .iter()
            .map(|(name, def)| {
                (
                    name.to_lowercase(),
                    (
                        def.dest.to_string(),
                        def.title.as_deref().unwrap_or("").to_string(),
                    ),
                )
            })
            .collect();
        let mut blocks = Vec::new();
        let mut headings = Vec::new();
        let mut starts = vec![0];
        let mut anchors = HashMap::new();
        let mut suffixes = HashMap::new();
        let mut depth = 0;
        let mut heading: Option<(usize, String, String)> = None;
        let mut anchor_text = String::new();
        let mut chunk_start = 0;
        for (event, range) in parser.into_offset_iter() {
            let mut kind = match event {
                Event::End(_) => {
                    depth -= 1;
                    if depth == 0
                        && let Some((id, tag, mut title)) = heading.take()
                    {
                        let explicit = title
                            .rsplit_once(" {#")
                            .and_then(|(_, tail)| tail.strip_suffix('}'))
                            .filter(|s| {
                                !s.is_empty()
                                    && !s.contains(['{', '}'])
                                    && !s.contains(char::is_whitespace)
                            })
                            .map(str::to_owned);
                        let base = if let Some(key) = explicit {
                            title.truncate(title.len() - key.len() - 4);
                            key
                        } else {
                            slug(&anchor_text)
                        };
                        let mut anchor = base.clone();
                        let num = suffixes.entry(base.clone()).or_insert(0usize);
                        while anchors.contains_key(&anchor) {
                            *num += 1;
                            anchor = format!("{base}-{num}");
                        }
                        anchors.insert(anchor, id);
                        headings.push((id, tag, title));
                    }
                    continue;
                }
                Event::Text(s) | Event::Code(s) => {
                    if let Some((_, _, title)) = &mut heading {
                        title.push_str(&s);
                        anchor_text.push_str(&s);
                    }
                    continue;
                }
                // Show literal inline markup (including C++ <T>) in the
                // outline, but keep existing fragment IDs markup-free.
                Event::InlineHtml(s) => {
                    if let Some((_, _, title)) = &mut heading {
                        title.push_str(&s);
                    }
                    continue;
                }
                Event::SoftBreak | Event::HardBreak => {
                    if let Some((_, _, title)) = &mut heading {
                        title.push(' ');
                        anchor_text.push(' ');
                    }
                    continue;
                }
                Event::Start(tag) => {
                    depth += 1;
                    if depth != 1 {
                        continue;
                    }
                    match tag {
                        Tag::Paragraph => "paragraph",
                        Tag::Heading { level, .. } => {
                            anchor_text.clear();
                            heading = Some((blocks.len(), level.to_string(), String::new()));
                            "heading"
                        }
                        Tag::CodeBlock(CodeBlockKind::Fenced(_)) => "fence",
                        Tag::CodeBlock(_) => "code_block",
                        Tag::List(Some(_)) => "ordered_list",
                        Tag::List(None) => "bullet_list",
                        Tag::BlockQuote(_) => "blockquote",
                        Tag::Table(_) => "table",
                        Tag::HtmlBlock => "html_block",
                        _ => continue,
                    }
                }
                Event::Rule if depth == 0 => "hr",
                _ => continue,
            };
            let start = line_at(&lines, range.start);
            let mut end = line_at(&lines, range.end.saturating_sub(1)) + 1;
            if let Some(&stop) = math.get(&start) {
                kind = "math_block";
                heading = None;
                end = stop;
            }
            if blocks.len() > *starts.last().unwrap()
                && (blocks.len() - starts.last().unwrap() >= size
                    || lines[start] - chunk_start >= 16384)
            {
                starts.push(blocks.len());
                chunk_start = lines[start];
            }
            blocks.push((kind, start, end));
        }
        Self {
            text,
            lines,
            blocks,
            starts,
            headings,
            anchors,
            references,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    fn byte(&self, line: usize) -> usize {
        self.lines.get(line).copied().unwrap_or(self.text.len())
    }
    pub fn len(&self) -> usize {
        self.blocks.len()
    }
    pub fn section(&self, block: usize) -> Option<usize> {
        self.headings
            .partition_point(|h| h.0 <= block)
            .checked_sub(1)
    }
    pub fn range(&self, chunk: usize) -> Range<usize> {
        self.starts[chunk]..self.starts.get(chunk + 1).copied().unwrap_or(self.len())
    }
    pub fn source(&self, start: usize, stop: usize) -> &str {
        &self.text[self.byte(start)
            ..self.byte(stop) - usize::from(stop > start && stop < self.lines.len())]
    }
    pub fn raw(&self, id: usize) -> &str {
        let (_, a, b) = self.blocks[id];
        self.source(a, b)
    }
    pub fn resolve(&self, href: &str) -> Option<usize> {
        let key = percent_decode_str(href.strip_prefix('#')?)
            .decode_utf8()
            .ok()?;
        if key.is_empty() {
            return (self.len() > 0).then_some(0);
        }
        self.anchors
            .get(key.as_ref())
            .or_else(|| self.anchors.get(&slug(&key)))
            .copied()
    }

    // Formatted text without layout padding. Tables use tab-separated cells.
    pub fn literal(&self, i: usize) -> String {
        self.block_text(i, true)
    }

    // Fully selected blocks need no layout, image decoding or rasterization.
    pub fn clipboard_text(&self, i: usize) -> String {
        self.block_text(i, false)
    }

    pub fn append_clipboard_blocks(&self, blocks: Range<usize>, out: &mut String) {
        for start in blocks.clone().step_by(64) {
            let end = (start + 64).min(blocks.end);
            if let Some(prose) = self.prose(start, end) {
                append_block(out, &prose);
            } else {
                for i in start..end {
                    append_block(out, &self.clipboard_text(i));
                }
            }
        }
    }

    fn block_text(&self, i: usize, image_links: bool) -> String {
        let mut out = String::new();
        let mut events = self.events(i).into_iter();
        while let Some(e) = events.next() {
            match e {
                Event::Text(s)
                | Event::Code(s)
                | Event::InlineHtml(s)
                | Event::Html(s)
                | Event::InlineMath(s)
                | Event::DisplayMath(s) => out.push_str(&s),
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let alt = alt_text(&mut events);
                    if image_links {
                        write!(out, "![{alt}]({dest_url})").unwrap()
                    } else {
                        out.push_str(&alt);
                    }
                }
                // Tight list items have no paragraph end before a nested block.
                Event::Start(
                    Tag::List(_)
                    | Tag::BlockQuote(_)
                    | Tag::CodeBlock(_)
                    | Tag::Table(_)
                    | Tag::Heading { .. }
                    | Tag::HtmlBlock,
                ) if !out.is_empty() && !out.ends_with('\n') => out.push('\n'),
                Event::Rule => out.push_str("---\n"),
                Event::SoftBreak => out.push(' '),
                Event::End(TagEnd::TableCell) => out.push('\t'),
                Event::End(TagEnd::TableRow | TagEnd::TableHead) => {
                    if out.ends_with('\t') {
                        out.pop();
                    }
                    out.push('\n');
                }
                Event::End(TagEnd::Item | TagEnd::Paragraph | TagEnd::Heading(_))
                    if !out.ends_with('\n') =>
                {
                    out.push('\n')
                }
                Event::HardBreak => out.push('\n'),
                _ => {}
            }
        }
        out.trim_matches('\n').into()
    }

    // Each view uses the same parser and block boundaries. Link definitions
    // are document-wide even if only one block is being rendered.
    pub fn events(&self, id: usize) -> Vec<Event<'static>> {
        let mut raw = Cow::Borrowed(self.raw(id));
        match self.blocks[id].0 {
            "math_block" => return vec![Event::DisplayMath(raw.trim().to_owned().into())],
            "heading" if raw.contains(" {#") => {
                static ID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                    regex::Regex::new(r"(?m) \{#[^\s{}]+\}([ \t#]*)$").unwrap()
                });
                raw = Cow::Owned(ID.replace(&raw, "$1").into_owned());
            }
            _ => {}
        }
        let (masked, math) = self.mask_math(&raw);
        let stream = self.parser(&masked);
        let mut out = Vec::new();
        let mut in_cell = false;
        for (mut event, _) in stream {
            if let Event::Start(Tag::Link {
                link_type: LinkType::Email,
                dest_url,
                ..
            }) = &mut event
            {
                *dest_url = format!("mailto:{dest_url}").into();
            }
            match &event {
                Event::Start(Tag::TableCell) => in_cell = true,
                Event::End(TagEnd::TableCell) => in_cell = false,
                Event::InlineHtml(tag)
                    if in_cell
                        && matches!(
                            tag.to_ascii_lowercase().as_str(),
                            "<br>" | "<br/>" | "<br />"
                        ) =>
                {
                    out.push(Event::HardBreak);
                    continue;
                }
                _ => {}
            }
            match event {
                Event::Text(s) if !math.is_empty() && s.contains(MARK) => {
                    for (i, t) in s.split(MARK).enumerate() {
                        if i % 2 == 1
                            && let Ok(n) = t.parse::<usize>()
                            && let Some(tex) = math.get(n)
                        {
                            out.push(Event::InlineMath((*tex).to_owned().into()));
                        } else if !t.is_empty() {
                            out.push(Event::Text(t.to_owned().into()));
                        }
                    }
                }
                e => out.push(e.into_static()),
            }
        }
        out
    }

    // Complete prose blocks need no terminal geometry. Refuse constructs
    // with view-dependent literals (links, math, images, tables, etc.).
    pub fn prose(&self, first: usize, stop: usize) -> Option<String> {
        let blocks = self.blocks.get(first..stop)?;
        let src = &self.text[self.byte(blocks.first()?.1)..self.byte(blocks.last()?.2)];

        if blocks.iter().any(|b| b.0 == "table")
            || src.contains(['$', '\\', '<', '~', '\t'])
            || src.contains("{#")
            || (!self.references.is_empty() && src.contains('['))
        {
            return None;
        }
        let mut result = String::with_capacity(src.len());
        let mut count = 0;
        for event in Parser::new(src) {
            match event {
                Event::Start(Tag::Heading { .. } | Tag::Paragraph) => {
                    if count > 0 {
                        result.push_str("\n\n");
                    }
                    count += 1;
                }
                Event::Text(s) | Event::Code(s) if !s.chars().any(char::is_control) => {
                    result.push_str(&s)
                }
                Event::End(_) | Event::Start(Tag::Strong | Tag::Emphasis) => (),
                _ => return None,
            }
        }
        (count == blocks.len()).then_some(result)
    }
}

// Preserve the original delimiters for selection and fallback. Inline math
// must be recognized before Markdown consumes TeX escapes and emphasis.
const MARK: char = '\u{e000}';
impl Index {
    fn parser<'a>(&'a self, src: &'a str) -> impl Iterator<Item = (Event<'a>, Range<usize>)> + 'a {
        Parser::new_with_broken_link_callback(
            src,
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
            Some(|link: BrokenLink<'_>| {
                self.references
                    .get(&link.reference.to_lowercase())
                    .map(|(url, title)| (url.clone().into(), title.clone().into()))
            }),
        )
        .into_offset_iter()
    }
    fn mask_math<'a>(&self, s: &'a str) -> (Cow<'a, str>, Vec<&'a str>) {
        if (!s.contains('$') && !s.contains("\\(")) || s.contains(MARK) {
            return (Cow::Borrowed(s), vec![]);
        }
        let mut math = Vec::new();
        let mut out = String::new();
        let mut last = 0;
        let mut i = 0;
        let bytes = s.as_bytes();
        // The end event spans the entire link. The previous child's end is
        // the end of the visible label, just before the destination or reference.
        let mut previous = 0;
        let mut protected = self
            .parser(s)
            .filter_map(|(e, r)| {
                let last = previous;
                previous = if matches!(e, Event::Start(_)) {
                    r.start
                } else {
                    r.end
                };
                match e {
                    Event::Code(_) | Event::Start(Tag::CodeBlock(_)) | Event::Html(_) => Some(r),
                    // Comparisons like x<y>z may look like a tag to Markdown.
                    Event::InlineHtml(t) if t.contains(['$', '\\']) => Some(r),
                    Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) => {
                        match link_type {
                            LinkType::Inline | LinkType::Reference | LinkType::ReferenceUnknown => {
                                Some(r.start..r.start + 1)
                            }
                            // In autolinks and shortcuts the label itself defines the target.
                            _ => Some(r),
                        }
                    }
                    Event::End(TagEnd::Link | TagEnd::Image) => Some(last..r.end),
                    _ => None,
                }
            })
            .peekable();
        while i < bytes.len() {
            while protected.peek().is_some_and(|r| r.end <= i) {
                protected.next();
            }
            if let Some(r) = protected.peek()
                && r.start <= i
            {
                i = r.end;
                continue;
            }
            let close: &[u8] = match bytes[i] {
                b'\\' if bytes.get(i + 1) == Some(&b'(') => b"\\)",
                b'\\' => {
                    i += 2;
                    continue;
                }
                b'$' if bytes.get(i + 1) == Some(&b'$') => b"$$",
                b'$' if !bytes.get(i + 1).is_some_and(u8::is_ascii_whitespace) => b"$",
                _ => {
                    i += 1;
                    continue;
                }
            };
            let mut j = i + close.len();
            let limit = protected.peek().map_or(bytes.len(), |r| r.start);
            while j < limit && j - i <= 4096 && !matches!(bytes[j], b'\n' | 96) {
                if bytes[j..].starts_with(close) {
                    break;
                }
                j += if bytes[j] == b'\\' { 2 } else { 1 };
            }
            if j <= i + close.len()
                || j + close.len() > limit
                || !bytes[j..].starts_with(close)
                || (close == b"$"
                    && (bytes[j - 1].is_ascii_whitespace()
                        || bytes.get(j + 1).is_some_and(u8::is_ascii_digit)))
            {
                i += close.len();
                continue;
            }
            out.push_str(&s[last..i]);
            out.push_str(&format!("{MARK}{}{MARK}", math.len()));
            last = j + close.len();
            math.push(&s[i..last]);
            i = last;
        }
        if math.is_empty() {
            return (Cow::Borrowed(s), math);
        }
        out.push_str(&s[last..]);
        (Cow::Owned(out), math)
    }
}

pub fn alt_text<'a>(events: &mut impl Iterator<Item = Event<'a>>) -> String {
    let mut out = String::new();
    let mut depth = 1;
    for e in events {
        match e {
            Event::Start(Tag::Image { .. }) => depth += 1,
            Event::End(TagEnd::Image) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) | Event::InlineMath(s) => {
                out.push_str(&s)
            }
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            _ => {}
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offsets() {
        let d = Index::build("# **章节**\r\n\r\np\n\n# 章节\n\n## End {#fin}\n".into(), 2);
        assert_eq!(d.starts, [0, 2]);
        assert_eq!(d.resolve("#章节-1"), Some(2));
        assert_eq!(d.resolve("#fin"), Some(3));
        assert_eq!(d.source(2, 3), "p");
        assert_eq!(d.headings[2].2, "End");
    }
    #[test]
    fn display() {
        let d = Index::build("~~~\n$$x$$\n~~~\nA\n$$\nx_1\n$$\nB".into(), 1);
        assert_eq!(
            d.blocks,
            [
                ("fence", 0, 3),
                ("paragraph", 3, 4),
                ("math_block", 4, 7),
                ("paragraph", 7, 8)
            ]
        );
        assert_eq!(d.raw(2), "$$\nx_1\n$$");
    }
    #[test]
    fn display_delimiters_cannot_borrow_a_closer_from_code() {
        let doc = Index::build("$$\n~~~sh\necho hi\n$$\n~~~\n\n# End".into(), 32);
        assert_eq!(doc.resolve("#end"), Some(2));
        assert_eq!(doc.literal(1), "echo hi\n$$");
        let doc = Index::build("`begin\n$$n^2$$\nend`\n\n$$x<y>z$$".into(), 32);
        assert_eq!(doc.literal(0), "begin $$n^2$$ end");
        assert_eq!(doc.blocks[1].0, "math_block");
    }

    #[test]
    fn math_in_labels_does_not_change_targets() {
        let raw = "[$x^2$](https://host/$id$) ![pic](img-$id$.png) [go][ref$id$] \
            <https://host/$x$> <a@example.org> $x<y>z$\n\n[ref$id$]: README.md";
        let doc = Index::build(raw.into(), 64);
        let events = doc.events(0);
        let urls = events
            .iter()
            .filter_map(|e| match e {
                Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                    Some(dest_url.as_ref())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            urls,
            [
                "https://host/$id$",
                "img-$id$.png",
                "README.md",
                "https://host/$x$",
                "mailto:a@example.org"
            ]
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, Event::InlineMath(_)))
                .count(),
            2
        );
    }

    #[test]
    fn tight_list_literals_separate_nested_blocks() {
        let s = "- parent\n  - child\n  - next\n- example\n  ~~~sh\n  echo ok\n  ~~~\n- text\n  > quote";
        let doc = Index::build(s.into(), 64);
        assert_eq!(
            doc.literal(0),
            "parent\nchild\nnext\nexample\necho ok\ntext\nquote"
        );
    }

    #[test]
    fn references() {
        let d = Index::build("[go][ref]\n\n# End\n\n[ref]: #end\n".into(), 1);
        assert!(
            d.events(0)
                .iter()
                .any(|e| matches!(e,Event::Start(Tag::Link{dest_url,..}) if &**dest_url=="#end"))
        );
    }
}
