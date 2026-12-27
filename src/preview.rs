//! Live two-pane monitor used by the selection demo. Uses the same public
//! socket queries as any external tool and only fetches changed ranges.
use crate::{
    STOP,
    layout::{clean, truncate},
    session,
};
use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    terminal,
};
use std::{
    io::{self, Write},
    path::Path,
    sync::atomic::Ordering,
    time::Duration,
};
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
struct Pane {
    id: String,
    text: String,
    label: String,
}
impl Pane {
    fn update(&mut self, title: &str, status: Option<&serde_json::Value>) -> Result<bool> {
        let sid = status.and_then(|v| v["session_id"].as_str());
        let current = status.and_then(|v| v["selection_id"].as_str());
        let key = current.or(sid).unwrap_or("—");
        if key == self.id {
            return Ok(false);
        }
        self.label = format!("{title}   {key}");
        self.text = if let Some(id) = current {
            let data = session::query(id.to_owned(), false)?;
            let Some(text) = data["text"].as_str() else {
                return Ok(true);
            };
            format!(
                "L{}–{} · {} 字符\n\n{}",
                data["start_line"],
                data["end_line"],
                text.chars().count(),
                text.chars().take(8192).collect::<String>()
            )
        } else if sid.is_some() {
            "用鼠标拖选或按 v 选择文字".into()
        } else {
            "等待打开文档".into()
        };
        self.id = key.into();
        Ok(true)
    }
    fn rows(&self, width: usize, height: usize) -> Vec<String> {
        let mut rows = vec![truncate(&clean(&self.label), width).to_owned()];
        let text = clean(&self.text);
        for mut line in text.split('\n') {
            loop {
                if rows.len() >= height {
                    return rows;
                }
                let s = truncate(line, width);
                rows.push(s.to_owned());
                if s.is_empty() || s.len() == line.len() {
                    break;
                }
                line = &line[s.len()..];
            }
        }
        rows
    }
}
pub fn watch(path: &Path, html_sid: Option<&str>) -> Result<()> {
    let _screen = crate::pager::Screen::enter(false)?;
    let mut left = Pane::default();
    let mut right = Pane::default();
    let mut old = (0, 0);
    while !STOP.load(Ordering::Relaxed) {
        let all = session::sessions()?;
        let find = |view: &str| {
            all.iter()
                .filter(|v| {
                    v["document"] == path.to_string_lossy().as_ref()
                        && v["view"] == view
                        && (view != "html" || html_sid.is_none_or(|sid| sid == v["session_id"]))
                })
                .max_by_key(|v| !v["selection_id"].is_null())
        };
        let l = left.update("终端", find("terminal"))?;
        let r = right.update("HTML", find("html"))?;
        let size = terminal::size()?;
        if l || r || size != old {
            let (cols, lines) = size;
            let w = (cols.saturating_sub(5) / 2).max(2) as usize;
            let h = lines.saturating_sub(1) as usize;
            let a = left.rows(w, h);
            let b = right.rows(w, h);
            let mut out = io::stdout().lock();
            for i in 0..h {
                let x = a.get(i).map_or("", String::as_str);
                let y = b.get(i).map_or("", String::as_str);
                let color = if i == 0 { "\x1b[1;36m" } else { "" };
                write!(
                    out,
                    "\x1b[{};1H\x1b[2K{color} {}{} │ {}\x1b[0m",
                    i + 1,
                    x,
                    " ".repeat(w.saturating_sub(x.width())),
                    y
                )?;
            }
            write!(
                out,
                "\x1b[{lines};1H\x1b[2K\x1b[2m{}\x1b[0m",
                truncate(
                    " 实时选区   Esc 清空选区   ·   在此面板按 q 退出预览",
                    cols.saturating_sub(1) as usize
                )
            )?;
            out.flush()?;
            old = size;
        }
        if event::poll(Duration::from_millis(100))?
            && let Event::Key(k) = event::read()?
            && (k.code == KeyCode::Char('q')
                || k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
        {
            break;
        }
    }
    Ok(())
}
