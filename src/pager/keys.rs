//! Translate terminal input once, before dispatch to the reader or outline.
use crossterm::event::{KeyCode as Key, KeyEvent, KeyModifiers as Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Quit,
    Close,
    Cancel,
    Contents,
    Browser,
    Find { backwards: bool },
    Repeat { reverse: bool },
    Up,
    Down,
    Left,
    Right,
    LineStart,
    LineEnd,
    First,
    Last,
    NextWord,
    PreviousWord,
    PreviousHeading,
    NextHeading,
    Page { down: bool, half: bool },
    Select { linewise: bool },
    Yank,
    Swap,
    Back,
    Tab,
    CycleLink,
    Enter,
    Ignore,
}

impl Action {
    pub fn distance(self, height: usize) -> Option<isize> {
        match self {
            Self::Up => Some(-1),
            Self::Down => Some(1),
            Self::Page { down, half } => {
                let steps = if half {
                    height / 2
                } else {
                    height.saturating_sub(1)
                };
                Some(steps.max(1) as isize * if down { 1 } else { -1 })
            }
            _ => None,
        }
    }
}

pub(super) fn decode(event: KeyEvent, pending_g: &mut bool) -> Action {
    use Action::*;
    let g = std::mem::take(pending_g);
    if event.modifiers.intersects(Mods::ALT | Mods::SUPER) {
        return Ignore;
    }
    let ctrl = event.modifiers.contains(Mods::CONTROL);
    match (event.code, ctrl) {
        (Key::Char('c'), true) => Quit,
        (Key::Char('q'), false) => Close,
        (Key::Esc, _) => Cancel,
        (Key::Char('t'), false) => Contents,
        (Key::Char('O'), false) => Browser,
        (Key::Char('/' | '?'), false) => Find {
            backwards: event.code == Key::Char('?'),
        },
        (Key::Char('n' | 'N'), false) => Repeat {
            reverse: event.code == Key::Char('N'),
        },
        (Key::Char('o' | 'h'), true) | (Key::Backspace, _) => Back,
        (Key::Tab, _) | (Key::Char('i'), true) => Tab,
        (Key::BackTab, _) => CycleLink,
        (Key::Enter, _) => Enter,
        (Key::Char('v' | 'V'), false) => Select {
            linewise: event.code == Key::Char('V'),
        },
        (Key::Char('o'), false) => Swap,
        (Key::Char('y'), false) => Yank,
        (Key::Up, _) | (Key::Char('k'), false) | (Key::Char('p'), true) => Up,
        (Key::Down, _) | (Key::Char('j'), false) | (Key::Char('n'), true) => Down,
        (Key::Left, _) | (Key::Char('h'), false) => Left,
        (Key::Right, _) | (Key::Char('l'), false) => Right,
        (Key::Char('0'), false) => LineStart,
        (Key::Char('$'), false) => LineEnd,
        (Key::Char('w'), false) => NextWord,
        (Key::Char('b'), false) => PreviousWord,
        (Key::Char('['), false) => PreviousHeading,
        (Key::Char(']'), false) => NextHeading,
        (Key::Home, _) => First,
        (Key::Char('g'), false) if g => First,
        (Key::Char('g'), false) => {
            *pending_g = true;
            Ignore
        }
        (Key::End, _) | (Key::Char('G'), false) => Last,
        (Key::Char('d'), true) => Page {
            down: true,
            half: true,
        },
        (Key::Char('u'), true) => Page {
            down: false,
            half: true,
        },
        (Key::Char('f'), true) | (Key::PageDown, _) | (Key::Char(' '), false) => Page {
            down: true,
            half: false,
        },
        (Key::Char('b'), true) | (Key::PageUp, _) => Page {
            down: false,
            half: false,
        },
        _ => Ignore,
    }
}
