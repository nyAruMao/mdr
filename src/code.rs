//! Shared code block parsing and offline syntax highlighting.
use pulldown_cmark::{CodeBlockKind, Event, TagEnd};
use std::sync::LazyLock;
use syntect::{
    easy::ScopeRangeIterator,
    parsing::{ParseState, Scope, ScopeStack, SyntaxSet},
};

pub fn block(
    kind: CodeBlockKind<'_>,
    events: &mut impl Iterator<Item = Event<'static>>,
) -> (String, String) {
    let language = match kind {
        CodeBlockKind::Fenced(info) => info
            .split_whitespace()
            .next()
            .filter(|s| {
                s.len() <= 32
                    && s.chars()
                        .all(|c| c.is_alphanumeric() || "_+#.-".contains(c))
            })
            .unwrap_or_default()
            .to_owned(),
        CodeBlockKind::Indented => String::new(),
    };
    let mut source = String::new();
    for e in events {
        match e {
            Event::Text(t) => source.push_str(&t),
            Event::End(TagEnd::CodeBlock) => break,
            _ => {}
        }
    }
    (language, source)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    Keyword,
    Name,
    Type,
    Literal,
    String,
    Comment,
}

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static RULES: LazyLock<Vec<(Scope, Tone)>> = LazyLock::new(|| {
    [
        ("comment", Tone::Comment),
        ("string", Tone::String),
        ("keyword", Tone::Keyword),
        ("storage", Tone::Keyword),
        ("entity.name.function", Tone::Name),
        ("variable.function", Tone::Name),
        ("support.function", Tone::Name),
        ("entity.name", Tone::Type),
        ("support.type", Tone::Type),
        ("support.class", Tone::Type),
        ("constant", Tone::Literal),
    ]
    .into_iter()
    .map(|(name, tone)| (Scope::new(name).unwrap(), tone))
    .collect()
});

pub fn spans<'a>(language: &str, source: &'a str) -> Vec<(&'a str, Tone)> {
    highlight(language, source).unwrap_or_else(|| vec![(source, Tone::Plain)])
}

// Bound the work for dumps and minified files. Parse before wrapping so
// strings and comments can span both source lines and terminal rows.
fn highlight<'a>(language: &str, source: &'a str) -> Option<Vec<(&'a str, Tone)>> {
    let language = language.to_ascii_lowercase();
    let token = match language.as_str() {
        "" | "text" | "plaintext" | "txt" | "mermaid" => return None,
        "shell" | "bash" => "sh",
        name => name,
    };
    if source.len() > 65536 || source.lines().any(|line| line.len() > 2048) {
        return None;
    }
    let mut parser = ParseState::new(SYNTAXES.find_syntax_by_token(token)?);
    let mut stack = ScopeStack::new();
    let mut spans = Vec::new();
    let (mut offset, mut start, mut tone) = (0, 0, Tone::Plain);
    for line in source.split_inclusive('\n') {
        let ops = parser.parse_line(line, &SYNTAXES).ok()?;
        for (range, op) in ScopeRangeIterator::new(&ops, line) {
            stack.apply(op).ok()?;
            if range.is_empty() {
                continue;
            }
            let next = stack
                .as_slice()
                .iter()
                .rev()
                .find_map(|scope| {
                    RULES
                        .iter()
                        .find(|(prefix, _)| prefix.is_prefix_of(*scope))
                        .map(|(_, t)| *t)
                })
                .unwrap_or_default();
            if next != tone {
                let end = offset + range.start;
                if end > start {
                    spans.push((&source[start..end], tone));
                }
                start = end;
                tone = next;
            }
        }
        offset += line.len();
    }
    spans.push((&source[start..], tone));
    Some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_preserve_multiline_source() {
        let source = "def f():\n    # note\n    return \"\"\"中文\n  👩‍💻\"\"\"\n";
        let tokens = spans("Python", source);
        assert_eq!(tokens.iter().map(|(s, _)| *s).collect::<String>(), source);
        assert!(tokens.contains(&("def", Tone::Keyword)));
        assert!(
            tokens
                .iter()
                .any(|(s, t)| *t == Tone::String && s.contains("中文\n  👩‍💻"))
        );
        assert!(
            tokens
                .iter()
                .any(|(s, t)| *t == Tone::Comment && s.contains("note"))
        );
    }

    #[test]
    fn plain_fallback() {
        let source = "let x = 1;";
        for lang in ["", "mermaid", "no-such-language"] {
            assert_eq!(spans(lang, source), [(source, Tone::Plain)]);
        }
        assert!(highlight("rust", &"x".repeat(2049)).is_none());
        assert!(highlight("rust", &"x\n".repeat(32769)).is_none());
    }
}
