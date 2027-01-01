//! Source offsets, structural parsing and selection identity shared by both views.
use percent_encoding::percent_decode_str;
use pulldown_cmark::{BrokenLink, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::ops::Range;

type Heading = (usize, String, String);

type Block = (&'static str, usize, usize);

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_TASKLISTS
}

#[derive(Default)]
struct Footnote {
    number: usize,
    target: Option<String>,
    backlink: Option<String>,
}

#[derive(Default)]
struct Anchors {
    ids: BTreeMap<String, usize>,
    suffixes: HashMap<String, usize>,
    names: HashMap<usize, String>,
}

impl Anchors {
    fn add(&mut self, base: String, block: usize) {
        let mut name = base.clone();
        let n = self.suffixes.entry(base.clone()).or_default();
        while self.ids.contains_key(&name) {
            *n += 1;
            name = format!("{base}-{n}");
        }
        self.ids.insert(name.clone(), block);
        self.names.insert(block, name);
    }

    fn href(&mut self, block: usize, name: String) -> String {
        if !self.names.contains_key(&block) {
            self.add(name, block);
        }
        format!("#{}", self.names[&block].replace('%', "%25"))
    }

    // Reserve user IDs first. Number notes by first use, followed by
    // unreferenced definitions in source order.
    fn footnotes(
        &mut self,
        citations: Vec<(String, usize)>,
        definitions: Vec<(String, usize)>,
    ) -> HashMap<String, Footnote> {
        let mut footnotes = HashMap::<String, Footnote>::new();
        for (label, block) in citations {
            let number = footnotes.len() + 1;
            footnotes.entry(label).or_insert_with(|| Footnote {
                number,
                backlink: Some(self.href(block, format!("fnref-{number}"))),
                target: None,
            });
        }
        for (label, block) in definitions {
            let number = footnotes.len() + 1;
            let note = footnotes.entry(label).or_insert_with(|| Footnote {
                number,
                ..Footnote::default()
            });
            note.target
                .get_or_insert_with(|| self.href(block, format!("fn-{}", note.number)));
        }
        footnotes
    }
}

fn explicit_id(text: &str) -> Option<(&str, &str)> {
    let (body, tail) = text.rsplit_once(" {#")?;
    let id = tail.strip_suffix('}')?;
    (!id.is_empty() && !id.contains(['{', '}']) && !id.contains(char::is_whitespace))
        .then_some((body, id))
}

// Treat an empty anchor at the start of a paragraph as a location.
// Other source HTML remains literal text.
fn anchor_prefix(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    if !text.starts_with('<') {
        return None;
    }
    static ANCHOR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#"(?i)^<a\s+(?:name|id)\s*=\s*(?:"([^"\s<>]+)"|'([^'\s<>]+)')\s*>\s*</a>"#,
        )
        .unwrap()
    });
    let captures = ANCHOR.captures(text)?;
    let name = captures.get(1).or_else(|| captures.get(2))?;
    Some((text[captures[0].len()..].trim_start(), name.as_str()))
}

pub struct Index {
    text: String,
    pub(crate) search: std::sync::Mutex<Option<std::sync::Arc<crate::search::Search>>>,
    lines: Vec<usize>,
    pub blocks: Vec<Block>,
    pub starts: Vec<usize>,
    pub headings: Vec<Heading>,
    pub anchors: BTreeMap<String, usize>,
    footnotes: HashMap<String, Footnote>,
    note_stubs: HashMap<usize, String>,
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
        let options = options();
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
        let mut anchors = Anchors::default();
        let mut definitions = Vec::new();
        let mut citations = Vec::new();
        let mut note_stubs = HashMap::<usize, String>::new();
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
                        let base = if let Some((body, key)) = explicit_id(&title) {
                            let key = key.to_owned();
                            title.truncate(body.len());
                            key
                        } else {
                            slug(&anchor_text)
                        };
                        anchors.add(base, id);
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
                Event::FootnoteReference(label) => {
                    let block = blocks.len() - 1;
                    citations.push((label.to_lowercase(), block));
                    // GFM resolves references only when the same parser sees
                    // a definition. Supply just the labels used by this block.
                    let stubs = note_stubs.entry(block).or_default();
                    write!(stubs, "\n\n{}: .", &text[range]).unwrap();
                    continue;
                }
                Event::Start(tag) => {
                    if let Tag::FootnoteDefinition(label) = &tag {
                        let block = if depth == 0 {
                            blocks.len()
                        } else {
                            blocks.len() - 1
                        };
                        definitions.push((label.to_lowercase(), block));
                    }
                    depth += 1;
                    if depth != 1 {
                        continue;
                    }
                    match tag {
                        Tag::Paragraph => {
                            let mut body = text[range.clone()].trim_end();
                            if let Some((rest, name)) = anchor_prefix(body) {
                                anchors.add(name.to_owned(), blocks.len());
                                if rest.is_empty() {
                                    // A standalone marker belongs to the following block.
                                    continue;
                                }
                                body = rest;
                            }
                            if let Some((_, name)) = explicit_id(body) {
                                anchors.add(name.to_owned(), blocks.len());
                            }
                            "paragraph"
                        }
                        Tag::FootnoteDefinition(_) => "footnote",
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
        anchors.ids.retain(|_, block| *block < blocks.len());
        let footnotes = anchors.footnotes(citations, definitions);
        Self {
            text,
            search: Default::default(),
            lines,
            blocks,
            starts,
            headings,
            anchors: anchors.ids,
            footnotes,
            note_stubs,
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

    pub fn note_marker(&self, label: &str, definition: bool) -> (String, Option<&str>) {
        let Some(note) = self.footnotes.get(&label.to_lowercase()) else {
            return (format!("[^{label}]"), None);
        };
        if definition {
            (format!("[{}]", note.number), note.backlink.as_deref())
        } else {
            let digits = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
            let marker = note
                .number
                .to_string()
                .bytes()
                .map(|d| digits[(d - b'0') as usize])
                .collect();
            (marker, note.target.as_deref())
        }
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
                Event::FootnoteReference(label) => out.push_str(&self.note_marker(&label, false).0),
                Event::Start(Tag::FootnoteDefinition(label)) => {
                    out.push_str(&self.note_marker(&label, true).0);
                    out.push(' ');
                }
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
            "paragraph" => {
                let source = self.raw(id);
                let source = anchor_prefix(source).map_or(source, |(rest, _)| rest);
                raw =
                    Cow::Borrowed(explicit_id(source.trim_end()).map_or(source, |(body, _)| body));
            }
            "heading" if raw.contains(" {#") => {
                static ID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                    regex::Regex::new(r"(?m) \{#[^\s{}]+\}([ \t#]*)$").unwrap()
                });
                raw = Cow::Owned(ID.replace(&raw, "$1").into_owned());
            }
            _ => {}
        }
        let (mut masked, math) = self.mask_math(&raw);
        let end = masked.len();
        if let Some(stubs) = self.note_stubs.get(&id) {
            masked.to_mut().push_str(stubs);
        }
        let stream = self.parser(&masked).take_while(|(_, r)| r.start < end);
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
                Event::TaskListMarker(done) => {
                    out.push(Event::Text(if done { "☑ " } else { "☐ " }.into()))
                }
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
            || src.contains("[^")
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
            options(),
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
    fn footnotes_resolve_across_chunks_and_preserve_source() {
        let doc = Index::build(
            concat!(
                "# Title {#fn-1}\n\n",
                "See[^First]: again[^first] and another[^two]. {#example}\n\n",
                "[^two]: *Second* note.\n\n",
                "[^First]: Text with [^two].\n\n    More text.\n\n",
                "[^unused]: Standalone.\n\n",
                "Unknown[^none] and literal `[^First]`.\n\n",
                "~~~\n[^First]: code\n~~~"
            )
            .into(),
            1,
        );
        assert_eq!(doc.len(), 7);
        assert_eq!(doc.resolve("#fn-1"), Some(0));
        assert_eq!(doc.resolve("#example"), Some(1));
        assert_eq!(doc.resolve("#fn-1-1"), Some(3));
        assert_eq!(doc.note_marker("first", true).1, Some("#example"));
        assert_eq!(doc.note_marker("two", true).1, Some("#example"));
        assert_eq!(doc.literal(1), "See¹: again¹ and another².");
        assert!(doc.raw(1).ends_with("[^two]. {#example}"));
        assert_eq!(doc.literal(2), "[2] Second note.");
        assert_eq!(doc.literal(3), "[1] Text with ².\nMore text.");
        assert_eq!(doc.literal(4), "[3] Standalone.");
        assert_eq!(doc.note_marker("unused", true).1, None);
        assert_eq!(doc.literal(5), "Unknown[^none] and literal [^First].");
        assert_eq!(doc.literal(6), "[^First]: code");
        let mut clipboard = String::new();
        doc.append_clipboard_blocks(1..4, &mut clipboard);
        assert_eq!(
            clipboard,
            "See¹: again¹ and another².\n\n[2] Second note.\n\n[1] Text with ².\nMore text."
        );
    }

    #[test]
    fn empty_anchors_target_text_without_executing_html() {
        let d = Index::build(
            "<a id=\"first\"></a>\n\n# Intro\n\n<a name='ex'></a> **Example**\n\n<a id='bad' onclick='x'></a>\n\n<a id='end'></a>".into(),
            1,
        );
        assert_eq!(d.len(), 3);
        assert_eq!(d.resolve("#first"), Some(0));
        assert_eq!(d.resolve("#intro"), Some(0));
        assert_eq!(d.resolve("#ex"), Some(1));
        assert_eq!(d.literal(1), "Example");
        assert_eq!(d.resolve("#bad"), None);
        assert!(d.literal(2).contains("onclick"));
        assert_eq!(d.resolve("#end"), None);
    }

    #[test]
    fn paragraph_ids_and_task_lists() {
        let d = Index::build(
            "**Example** {#例子}\n\n# Title {#例子}\n\nCode `x {#code}`\n\n- [x] done\n- [ ] pending".into(),
            1,
        );
        assert_eq!(d.resolve("#%E4%BE%8B%E5%AD%90"), Some(0));
        assert_eq!(d.resolve("#例子-1"), Some(1));
        assert_eq!(d.headings.len(), 1);
        assert_eq!(d.literal(0), "Example");
        assert_eq!(d.resolve("#code"), None);
        assert_eq!(d.literal(2), "Code x {#code}");
        assert_eq!(d.literal(3), "☑ done\n☐ pending");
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
