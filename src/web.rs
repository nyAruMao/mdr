//! Only the embedded frontend and this document's chunks are reachable.
mod activation;
mod launcher;
use crate::{
    STOP,
    code::{self, Tone},
    document::{Index, alt_text},
    layout::Location,
    links::external,
    math, picture, search,
    session::{self, Session, Span},
    state,
};
use anyhow::Result;
pub use launcher::{Tabs, launch, open_browser};
use pulldown_cmark::{CowStr, Event, Tag, TagEnd, html};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fmt::Write as _,
    io::Read,
    sync::{Arc, LazyLock, OnceLock, atomic::Ordering},
    thread,
    time::Duration,
};
use tiny_http::{Header, Method, Request, Response, Server};

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn link(state: &Session, href: &str) -> String {
    let url = esc(href);
    if let Some(i) = state.doc.resolve(href) {
        format!("<a href=\"{url}\" data-target=\"{i}\">")
    } else if external(href) {
        format!("<a href=\"{url}\" target=\"_blank\" rel=\"noreferrer\">")
    } else if let Some(n) = state.library.register(state, href) {
        let root = if state.number == 0 { "" } else { "../../" };
        let target = if n == 0 {
            String::new()
        } else {
            format!("doc/{n}/")
        };
        let hash = href.find('#').map_or("", |i| &href[i..]);
        format!(
            r#"<a data-file href="{root}{target}{}" title="{url}">"#,
            esc(hash)
        )
    } else {
        format!("<a title=\"{url}\" aria-disabled=\"true\">")
    }
}
fn image(state: &Session, images: bool, src: &str, alt: &str) -> String {
    let literal = esc(&format!("![{alt}]({src})"));
    let label = esc(if alt.is_empty() { src } else { alt });
    let description = esc(alt);
    if images && let Some(mut img) = picture::local(&state.base, src) {
        if img.width() > 2048 || img.height() > 2048 {
            img = img.thumbnail(2048, 2048)
        }
        if let Some(data) = picture::encode(&img) {
            return format!(
                "<img data-literal=\"{literal}\" data-alt=\"{description}\" alt=\"{label}\" src=\"data:image/png;base64,{data}\">"
            );
        }
    }
    format!("<span data-literal=\"{literal}\" data-alt=\"{description}\">[图片 · {label}]</span>")
}
fn formula(tex: &str, block: bool) -> String {
    let kind = if block { "block" } else { "inline" };
    let raw = esc(tex);
    let inner = math::mathml(tex, block)
        .map(|s| s.replace(" style=\"", " data-layout=\""))
        .unwrap_or_else(|| format!("<code>{raw}</code>"));
    format!("<span class=\"formula math-{kind}\" data-literal=\"{raw}\">{inner}</span>")
}
fn code_block(language: &str, source: &str) -> String {
    if language.eq_ignore_ascii_case("mermaid") {
        return format!(
            r#"<pre><code class="language-mermaid">{}</code></pre>"#,
            esc(source)
        );
    }
    let mut out = if language.is_empty() {
        r#"<pre class="source"><code>"#.to_string()
    } else {
        let tag = esc(language);
        format!(r#"<pre class="source" data-lang="{tag}"><code class="language-{tag}">"#)
    };
    for (text, tone) in code::spans(language, source) {
        let class = match tone {
            Tone::Plain => {
                out.push_str(&esc(text));
                continue;
            }
            Tone::Keyword => "keyword",
            Tone::Name => "name",
            Tone::Type => "type",
            Tone::String => "string",
            Tone::Literal => "literal",
            Tone::Comment => "comment",
        };
        write!(out, r#"<span class="{class}">{}</span>"#, esc(text)).unwrap();
    }
    out.push_str("</code></pre>");
    out
}

// Curly quotes, dashes and ellipses share code points across scripts. Keep
// CJK punctuation with its neighbours without widening English contractions
// in the same paragraph. Leave the text and its HTML escaping to pulldown.
const SHARED_MARKS: [char; 6] = ['“', '”', '‘', '’', '…', '—'];

fn prose<'a>(text: CowStr<'a>, out: &mut Vec<Event<'a>>) {
    static RUN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}“”‘’…—]+").unwrap()
    });
    let mut start = 0;
    for run in RUN.find_iter(&text) {
        let part = run.as_str();
        if !part.contains(SHARED_MARKS)
            || (part.trim_matches(SHARED_MARKS).is_empty() && !matches!(part, "……" | "——"))
        {
            continue;
        }
        if start < run.start() {
            out.push(Event::Text(text[start..run.start()].to_owned().into()));
        }
        out.push(Event::InlineHtml(r#"<span class="cjk">"#.into()));
        out.push(Event::Text(part.to_owned().into()));
        out.push(Event::InlineHtml("</span>".into()));
        start = run.end();
    }
    if start == 0 {
        out.push(Event::Text(text));
    } else if start < text.len() {
        out.push(Event::Text(text[start..].to_owned().into()));
    }
}

fn fragment(state: &Session, images: bool, chunk: usize) -> String {
    let mut out = String::new();
    for i in state.doc.range(chunk) {
        let mut events = state.doc.events(i).into_iter().peekable();
        let mut safe = vec![];
        while let Some(e) = events.next() {
            // Source HTML never becomes markup. All links and images use
            // the reader's own allowlist instead of default HTML rendering.
            let item = match e {
                Event::Text(t) if t.contains(SHARED_MARKS) => {
                    prose(t, &mut safe);
                    continue;
                }
                Event::Html(t) | Event::InlineHtml(t) => Event::Text(t),
                Event::FootnoteReference(ref label)
                | Event::Start(Tag::FootnoteDefinition(ref label)) => {
                    let definition = matches!(e, Event::Start(_));
                    let (marker, href) = state.doc.note_marker(label, definition);
                    let marker = esc(&marker);
                    let marker = match href {
                        Some(href) => format!("{}{marker}</a>", link(state, href)),
                        None => marker,
                    };
                    if definition {
                        safe.push(Event::Html(r#"<aside class="footnote">"#.into()));
                        if let Some(paragraph) =
                            events.next_if(|e| matches!(e, Event::Start(Tag::Paragraph)))
                        {
                            safe.push(paragraph);
                        }
                        Event::InlineHtml(format!("{marker} ").into())
                    } else {
                        Event::InlineHtml(marker.into())
                    }
                }
                Event::End(TagEnd::FootnoteDefinition) => Event::Html("</aside>".into()),
                Event::Start(Tag::CodeBlock(kind)) => {
                    let (lang, source) = code::block(kind, &mut events);
                    Event::Html(code_block(&lang, &source).into())
                }
                Event::Start(Tag::HtmlBlock) => Event::Html("<pre>".into()),
                Event::End(TagEnd::HtmlBlock) => Event::Html("</pre>".into()),
                Event::Start(Tag::Image { dest_url, .. }) => Event::InlineHtml(
                    image(state, images, &dest_url, &alt_text(&mut events)).into(),
                ),
                Event::Start(Tag::Link { dest_url, .. }) => {
                    Event::InlineHtml(link(state, &dest_url).into())
                }
                Event::End(TagEnd::Link) => Event::InlineHtml("</a>".into()),
                Event::InlineMath(t) => Event::InlineHtml(formula(&t, false).into()),
                Event::DisplayMath(t) => Event::Html(formula(&t, true).into()),
                e => e,
            };
            safe.push(item);
        }
        let mut body = String::new();
        html::push_html(&mut body, safe.into_iter());
        if body.contains("<table>") {
            // Scroll the table itself so the active block indicator stays visible.
            // Nested tables also need class-based alignment under the page CSP.
            body = body
                .replace("<table>", r#"<div class="table-scroll"><table>"#)
                .replace("</table>", "</table></div>")
                .replace(" style=\"text-align: ", " class=\"align-");
        }
        write!(
            out,
            "<div class=\"block\" data-id=\"{i}\" data-line=\"{}\">{}</div>",
            state.doc.blocks[i].1 + 1,
            body.trim()
        )
        .unwrap();
    }
    out
}
fn page(state: &Session, images: bool, detached: bool) -> String {
    let tab = match (detached, state.number) {
        (false, _) => "",
        (true, 0) => "tab",
        (true, _) => "../../tab",
    };
    let doc = &state.doc;
    let mut outline = String::new();
    for (i, tag, name) in &doc.headings {
        write!(outline, "<button data-id=\"{i}\" data-level=\"{tag}\">").unwrap();
        if name.contains(SHARED_MARKS) {
            let mut label = Vec::new();
            prose(name.as_str().into(), &mut label);
            html::push_html(&mut outline, label.into_iter());
        } else {
            outline.push_str(&esc(name));
        }
        outline.push_str("</button>");
    }
    let mut sections = String::new();
    for (n, start) in doc.starts.iter().enumerate() {
        write!(
            sections,
            "<section data-start=\"{start}\" data-count=\"{}\">",
            doc.range(n).len()
        )
        .unwrap();
        if n == 0 {
            sections.push_str(&fragment(state, images, 0));
        }
        sections.push_str("</section>");
    }
    let title = esc(&state.path.file_name().unwrap_or_default().to_string_lossy());
    let (header, tail) = include_str!("web/reader.html")
        .split_once("{{body}}")
        .unwrap();
    let (header, nav) = header.split_once("{{outline}}").unwrap();
    header
        .replace("{{session}}", &state.sid)
        .replace("{{title}}", &title)
        + &outline
        + &nav
            .replace("{{tab}}", tab)
            .replace("{{images}}", if images { "on" } else { "off" })
            .replace(
                "{{progress}}",
                if state.progress.is_some() {
                    "on"
                } else {
                    "off"
                },
            )
            .replace(
                "{{anchors}}",
                &esc(&serde_json::to_string(&doc.anchors).unwrap()),
            )
        + &sections
        + tail
}

#[derive(Deserialize, PartialEq, Clone)]
pub struct BrowserRange {
    first: usize,
    last: usize,
    text: Option<String>,
    edges: Option<[String; 2]>,
    position: Option<Value>,
}
#[derive(Deserialize)]
struct Update {
    sequence: u64,
    selection: Option<BrowserRange>,
}
#[derive(Deserialize)]
struct WebPosition {
    block: usize,
    fraction: f64,
    viewport: f64,
    updated_us: u64,
}
pub fn extract(doc: &Index, r: BrowserRange) -> Option<(String, usize, usize)> {
    let (mut first, mut last) = (r.first, r.last);
    if let Some(text) = r.text {
        return Some((text, first, last));
    }
    let mut parts = vec![];
    let mut a = first;
    let mut b = last + 1;
    if let Some([ref left, _]) = r.edges {
        if left.is_empty() {
            first += 1;
        } else {
            parts.push(left.clone());
        }
        a += 1;
        b -= 1;
    }
    if a < b {
        if let Some(text) = doc.prose(a, b) {
            parts.push(text)
        } else {
            parts.extend((a..b).map(|i| doc.literal(i)))
        }
    }
    if let Some([_, right]) = r.edges {
        if right.is_empty() {
            last = last.saturating_sub(1);
        } else {
            parts.push(right);
        }
    }
    parts.retain(|s| !s.is_empty());
    // An explicitly selected empty block still has a valid ID and source context.
    (first <= last).then(|| (parts.join("\n\n"), first, last))
}
fn reply(req: Request, code: u16, mime: &str, body: String) {
    send(
        req,
        mime,
        Response::from_string(body).with_status_code(code),
    )
}
fn send(req: Request, mime: &str, mut resp: Response<impl Read>) {
    for (k, v) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
        (
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; worker-src 'self'; style-src 'self'; font-src 'self'; img-src data:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'",
        ),
    ] {
        resp.add_header(Header::from_bytes(k, v).unwrap());
    }
    let _ = req.respond(resp);
}
const JSON: &str = "application/json; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";

// Zero selects the full article width. A new launch has a new port, so
// browser localStorage cannot carry a preference across reader sessions.
fn valid_width(width: &u8) -> bool {
    matches!(*width, 0 | 24..=60)
}

fn reading_width() -> u8 {
    state::dir()
        .and_then(|dir| state::read(&dir.join("reading-width.json")))
        .filter(valid_width)
        .unwrap_or(33)
}

struct Reader {
    state: Arc<Session>,
    host: String,
    prefix: String,
    initial: OnceLock<String>,
    tabs: Option<Arc<Tabs>>,
    images: bool,
}
impl Reader {
    fn handle(&self, mut req: Request) {
        let fail = |r, code| reply(r, code, JSON, "null".into());
        let header = |name| {
            req.headers()
                .iter()
                .find(|h| h.field.equiv(name))
                .map_or("", |h| h.value.as_str())
        };
        let Some(path) = req.url().strip_prefix(&self.prefix) else {
            return fail(req, 404);
        };
        if header("Host") != self.host {
            return fail(req, 404);
        }
        if req.method() == &Method::Get
            && path == "tab"
            && let Some(tabs) = &self.tabs
        {
            return tabs.connect(req);
        }
        let child;
        let (state, path) = if let Some(rest) = path.strip_prefix("doc/") {
            let Some((number, path)) = rest.split_once('/') else {
                return fail(req, 404);
            };
            let Some(id) = number.parse::<usize>().ok().filter(|n| *n != 0) else {
                return fail(req, 404);
            };
            let Ok(file) = self.state.document(id) else {
                return fail(req, 404);
            };
            child = file;
            (&child, path)
        } else {
            (self.state.as_ref(), path)
        };
        if req.method() == &Method::Post {
            let progress = state.progress.as_ref().filter(|_| path == "progress");
            let width_request = path == "width";
            let search_request = path == "search";
            if (progress.is_none() && !matches!(path, "selection" | "width" | "search"))
                || header("Origin") != format!("http://{}", self.host)
                || header("Content-Type").split(';').next() != Some("application/json")
            {
                return fail(req, 403);
            }
            let max = match path {
                "selection" => 4 * 1024 * 1024,
                "search" => 4096,
                _ => 512,
            };
            if !req.body_length().is_some_and(|n| (1..=max).contains(&n)) {
                return fail(req, 413);
            }
            let mut bytes = Vec::new();
            if req
                .as_reader()
                .take(max as u64 + 1)
                .read_to_end(&mut bytes)
                .is_err()
                || bytes.len() > max
            {
                return fail(req, 400);
            }
            if search_request {
                #[derive(Deserialize)]
                struct Find {
                    query: String,
                    from: usize,
                    backwards: bool,
                    index: Option<usize>,
                }
                let Ok(find) = serde_json::from_slice::<Find>(&bytes) else {
                    return fail(req, 400);
                };
                let Some(results) = search::Search::new(&state.doc, &find.query) else {
                    return fail(req, 400);
                };
                let index = find.index.unwrap_or_else(|| {
                    let range = results.in_block(find.from);
                    let boundary = if find.backwards {
                        range.end
                    } else {
                        range.start
                    };
                    results.index_at(boundary, find.backwards)
                });
                let hit = results.hit(&state.doc, index);
                return reply(req, 200, JSON, serde_json::to_string(&hit).unwrap());
            }
            if width_request {
                let Some(width) = serde_json::from_slice::<u8>(&bytes)
                    .ok()
                    .filter(valid_width)
                else {
                    return fail(req, 400);
                };
                let Some(dir) = state::dir() else {
                    return fail(req, 500);
                };
                if state::save(&dir.join("reading-width.json"), &width, || false).is_err() {
                    return fail(req, 500);
                }
                return reply(req, 200, JSON, "true".into());
            }
            if let Some(store) = progress {
                let Ok(pos) = serde_json::from_slice::<WebPosition>(&bytes) else {
                    return fail(req, 400);
                };
                let mut location = Location::new(pos.block, pos.fraction);
                location.viewport = Some(pos.viewport);
                if pos.block >= state.doc.len() || !location.valid_offsets() || pos.updated_us == 0
                {
                    return fail(req, 400);
                }
                if store.save(state, location, pos.updated_us).is_err() {
                    return fail(req, 500);
                }
                return reply(req, 200, JSON, "true".into());
            }
            let Ok(data) = serde_json::from_slice::<Update>(&bytes) else {
                return fail(req, 400);
            };
            if let Some(r) = &data.selection
                && (r.first > r.last
                    || r.last >= state.doc.len()
                    || r.text.as_ref().is_some_and(String::is_empty)
                    || r.edges.is_some() && (r.first == r.last || r.text.is_some()))
            {
                return fail(req, 400);
            }
            let id = state.update(data.selection.map(Span::Web), Some(data.sequence));
            return reply(req, 200, JSON, json!({"selection_id":id}).to_string());
        }
        if req.method() != &Method::Get {
            return fail(req, 405);
        }
        // Blockwise copying can span unmounted chunks. Return text for
        // this document only, without changing the published selection.
        if let Some(bounds) = path.strip_prefix("copy/") {
            let Some((first, last)) = bounds.split_once('/') else {
                return fail(req, 400);
            };
            let (Ok(a), Ok(b)) = (first.parse::<usize>(), last.parse::<usize>()) else {
                return fail(req, 400);
            };
            if a > b || b >= state.doc.len() {
                return fail(req, 400);
            }
            let mut text = String::new();
            state.doc.append_clipboard_blocks(a..b + 1, &mut text);
            return reply(req, 200, "text/plain; charset=utf-8", text);
        }
        let (mime, data) = match path {
            "progress" if state.progress.is_some() => {
                let pos = state.progress.as_ref().and_then(|store| store.load(state));
                (JSON, serde_json::to_string(&pos).unwrap())
            }
            path if path.is_empty()
                || path
                    .strip_prefix("?block=")
                    .is_some_and(|n| n.parse::<usize>().is_ok()) =>
            {
                // First-chunk math and image work belongs on the HTTP thread,
                // never on the terminal's input loop.
                let linked;
                let html = if state.number == 0 {
                    self.initial
                        .get_or_init(|| page(state, self.images, self.tabs.is_some()))
                } else {
                    linked = page(state, self.images, self.tabs.is_some());
                    &linked
                };
                (
                    HTML,
                    html.replacen("{{width}}", &reading_width().to_string(), 1),
                )
            }
            "STIXTwoMath.otf" => {
                // Reuse the terminal renderer's static font. A browser requests
                // it only when there is actual MathML in a mounted chunk.
                return send(
                    req,
                    "font/otf",
                    Response::from_data(latex_rust::STIX_TWO_MATH_OTF),
                );
            }
            "STIXTwoMath.OFL.txt" => (
                "text/plain; charset=utf-8",
                include_str!("web/vendor/STIXTwoMath.OFL.txt").to_owned(),
            ),
            "reader.js" => (JS, include_str!("web/reader.js").to_owned()),
            "diagram-worker.js" if self.images => {
                (JS, include_str!("web/diagram-worker.js").to_owned())
            }
            "mermaid.min.js" if self.images => {
                let data = include_bytes!("web/vendor/mermaid.min.js.gz");
                let resp = Response::from_data(data.as_slice())
                    .with_header(Header::from_bytes("Content-Encoding", "gzip").unwrap());
                return send(req, JS, resp);
            }
            "reader.css" => (
                "text/css; charset=utf-8",
                include_str!("web/reader.css").to_owned(),
            ),
            "selection" => (
                JSON,
                state.read(None, false).unwrap_or(Value::Null).to_string(),
            ),
            _ => {
                let Some(i) = path
                    .strip_prefix("chunk/")
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|i| *i < state.doc.starts.len())
                else {
                    return fail(req, 404);
                };
                (HTML, fragment(state, self.images, i))
            }
        };
        reply(req, 200, mime, data)
    }
}

// HTTP workers must not hold the process open on a half-written request.
pub fn start(state: Arc<Session>, images: bool, tabs: Option<Arc<Tabs>>) -> Result<String> {
    let server = Arc::new(Server::http("127.0.0.1:0").map_err(anyhow::Error::from_boxed)?);
    let host = server.server_addr().to_string();
    let prefix = format!("/{}/", session::random(24));
    let url = format!("http://{host}{prefix}");
    let reader = Arc::new(Reader {
        initial: OnceLock::new(),
        tabs,
        state,
        host,
        prefix,
        images,
    });
    for _ in 0..4 {
        let server = server.clone();
        let reader = reader.clone();
        thread::Builder::new()
            .name("mdr-html".into())
            .spawn(move || {
                while !STOP.load(Ordering::Relaxed) {
                    match server.recv_timeout(Duration::from_millis(150)) {
                        Ok(Some(req)) => reader.handle(req),
                        Ok(None) => continue,
                        Err(_) => break,
                    }
                }
            })?;
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(raw: &str) -> Session {
        Session::new(
            Index::build(raw.into(), 2),
            "doc.md".into(),
            ".".into(),
            "html",
        )
    }
    #[test]
    fn chunks() {
        let s = sample("# One\n\nparagraph\n\n# Two\n\n$x_1$\n\nlast");
        let initial = page(&s, false, false);
        assert!(initial.contains(">Two</button>"));
        assert!(!initial.contains("<math"));
        assert!(!initial.contains(">last<"));
        let part = fragment(&s, false, 1);
        assert!(part.contains("data-id=\"3\" data-line=\"7\""));
        assert!(part.contains("<msub>"));
    }
    #[test]
    fn html_as_text() {
        let s = sample(
            "<script>alert(1)</script>\n\n[bad](javascript:alert) ![remote](https://example.org/pic)",
        );
        let body = fragment(&s, true, 0);
        assert!(body.contains("&lt;script&gt;"));
        assert!(!body.contains("<script>"));
        assert!(!body.contains("href=\"javascript"));
        assert!(!body.contains("<img "));
    }
    #[test]
    fn email_and_case_insensitive_web_links() {
        let s = sample("<reader@example.org> [docs](HTTPS://example.org/$name$)");
        let part = fragment(&s, false, 0);
        assert!(part.contains(r#"href="mailto:reader@example.org""#));
        assert!(part.contains(r#"href="HTTPS://example.org/$name$""#));
        assert_eq!(part.matches(r#"target="_blank""#).count(), 2);
    }

    #[test]
    fn local_images() {
        let s = sample("![waves](waves.png)");
        assert!(fragment(&s, true, 0).contains("data:image/png;base64,"));
        assert!(!fragment(&s, false, 0).contains("<img "));
    }
    #[test]
    fn angle_brackets_in_labels_remain_literal() {
        let image = "![std::shared_ptr<T>](waves.png)";
        let s = sample(&format!("# Box<T>\n\n{image}"));
        assert_eq!(s.doc.resolve("#box"), Some(0));
        assert_eq!(s.doc.literal(1), image);
        assert!(page(&s, true, false).contains(">Box&lt;T&gt;</button>"));
        let body = fragment(&s, true, 0);
        assert!(body.contains(r#"alt="std::shared_ptr&lt;T&gt;""#));
        assert!(!body.contains("<T>"));
        assert!(fragment(&s, false, 0).contains("[图片 · std::shared_ptr&lt;T&gt;]"));
    }
    #[test]
    fn bad_math() {
        let s = sample(r"$$\frac{x}$$");
        assert!(fragment(&s, false, 0).contains(r"<code>$$\frac{x}$$</code>"));
    }
    #[test]
    fn table() {
        let s = sample("|名|值|\n|---|--:|\n|中|$x^2$|");
        let part = fragment(&s, false, 0);
        assert!(part.contains("class=\"align-right\""));
        assert!(!part.contains(" style="));
        assert_eq!(s.doc.literal(0), "名\t值\n中\t$x^2$");
    }
    #[test]
    fn partial_selection() {
        let s = sample("alpha\n\n# Two\n\n$x^2$\n\n![pic](a.png)\n\nomega");
        let range =
            serde_json::from_value(json!({"first":0,"last":4,"edges":["pha","om"]})).unwrap();
        let id = s.update(Some(Span::Web(range)), Some(1)).unwrap();
        assert_eq!(
            s.read(Some(&id), false).unwrap()["text"],
            "pha\n\nTwo\n\n$x^2$\n\n![pic](a.png)\n\nom"
        );
    }
    #[test]
    fn empty_edges_do_not_extend_source_context() {
        let s = sample("first\n\nmiddle\n\nlast");
        let range = serde_json::from_value(json!({"first":0,"last":2,"edges":["",""]})).unwrap();
        let id = s.update(Some(Span::Web(range)), Some(1)).unwrap();
        let selected = s.read(Some(&id), true).unwrap();
        assert_eq!(selected["text"], "middle");
        assert_eq!(selected["markdown"], "middle");

        let s = sample("~~~\n~~~");
        let empty = serde_json::from_value(json!({"first":0, "last":0, "position":"V"})).unwrap();
        let id = s.update(Some(Span::Web(empty)), Some(1)).unwrap();
        assert_eq!(s.read(Some(&id), true).unwrap()["markdown"], "~~~\n~~~");
    }
    #[test]
    fn stale_message() {
        let s = sample("abc");
        let range =
            Span::Web(serde_json::from_value(json!({"first":0,"last":0,"text":"a"})).unwrap());
        let id = s.update(Some(range.clone()), Some(10)).unwrap();
        s.update(None, Some(12));
        assert!(s.update(Some(range), Some(11)).is_none());
        assert!(s.read(Some(&id), false).is_none());
        assert!(s.read(None, false).is_none());
    }
}
