//! The query editor: several lines, each a [`LineEdit`] (the one-line field every input shares).
//! Enter splits a line, Backspace at a line's start joins it to the one above, the arrows move
//! between lines, a paste keeps its lines, and Cmd/Ctrl-/ comments a line out with LQL's `--`.
//!
//! A selection stays inside one line, except Cmd/Ctrl-A, which selects the whole query (to copy,
//! cut or replace it). Undo is the editor's: it steps back through the whole text.

use crate::line_edit::{Key, LineEdit};
use gpui::{App, ClipboardItem, FocusHandle, KeyDownEvent};
use std::time::{Duration, Instant};

/// The longest line.
const LINE: usize = 4000;
/// The longest query.
const LINES: usize = 200;
/// Typing that pauses for less than this undoes as one step.
const RUN: Duration = Duration::from_millis(700);
const HISTORY: usize = 200;

struct Snap {
    text: String,
    row: usize,
    caret: usize,
}

pub struct QueryEdit {
    pub lines: Vec<LineEdit>,
    /// The line the caret is in.
    pub row: usize,
    pub focus: FocusHandle,
    /// Cmd/Ctrl-A selected every line.
    all: bool,
    visible: usize,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    typed_at: Option<Instant>,
}

/// What a key did.
#[derive(Debug, PartialEq)]
pub enum Did {
    /// Not the editor's key.
    Pass,
    Escape,
    Moved,
    Edited,
}

impl QueryEdit {
    pub fn new(text: &str, focus: FocusHandle) -> Self {
        let mut edit = QueryEdit {
            lines: Vec::new(),
            row: 0,
            focus,
            all: false,
            visible: 100,
            undo: Vec::new(),
            redo: Vec::new(),
            typed_at: None,
        };
        edit.fill(text);
        edit
    }

    fn line(&self, text: &str) -> LineEdit {
        LineEdit::new(text.replace('\t', "  "), LINE, self.visible)
    }

    fn fill(&mut self, text: &str) {
        self.lines = text.replace("\r\n", "\n").split('\n').take(LINES).map(|line| self.line(line)).collect();
        // A query that ends with a newline does not show an empty last line for it.
        while self.lines.len() > 1 && self.lines.last().is_some_and(|l| l.text().is_empty()) {
            self.lines.pop();
        }
        self.row = self.lines.len() - 1;
        self.all = false;
    }

    /// Replaces the query from outside; the change can be undone.
    pub fn set(&mut self, text: &str) {
        self.record(false);
        self.fill(text);
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(LineEdit::text).collect::<Vec<_>>().join("\n")
    }

    /// How many characters a line shows.
    pub fn show(&mut self, visible: usize) {
        self.visible = visible;
        for line in &mut self.lines {
            line.show(visible);
        }
    }

    /// Adds a condition as a new last line (an empty last line is used).
    pub fn append(&mut self, condition: &str) {
        self.record(false);
        let line = self.line(condition);
        match self.lines.last_mut() {
            Some(last) if last.text().trim().is_empty() => *last = line,
            _ => self.lines.push(line),
        }
        self.focus_row(self.lines.len() - 1);
    }

    /// Puts the caret in line `row`, where a click put it.
    pub fn focus_row(&mut self, row: usize) {
        self.row = row.min(self.lines.len() - 1);
        self.all = false;
        for (index, line) in self.lines.iter_mut().enumerate() {
            if index != self.row {
                line.deselect();
            }
        }
    }

    /// Comments the caret's line out, or back in.
    pub fn toggle_comment(&mut self) {
        self.record(false);
        let line = &mut self.lines[self.row];
        let text = line.text().to_string();
        let caret = line.caret();
        let indent = text.len() - text.trim_start().len();
        let (new, shift) = match text[indent..].strip_prefix("--") {
            Some(rest) => {
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                (format!("{}{rest}", &text[..indent]), -((text.len() - indent - rest.len()) as isize))
            }
            None => (format!("{}-- {}", &text[..indent], &text[indent..]), 3),
        };
        line.set(new);
        line.place(caret.saturating_add_signed(shift));
    }

    // Undo

    fn snap(&self) -> Snap {
        Snap { text: self.text(), row: self.row, caret: self.lines[self.row].caret() }
    }

    /// Remembers the text before an edit. Typing in a run adds to the step that began it.
    fn record(&mut self, typing: bool) {
        let now = Instant::now();
        let run = typing && self.typed_at.is_some_and(|at| now.duration_since(at) < RUN);
        self.typed_at = typing.then_some(now);
        if run {
            return;
        }
        let snap = self.snap();
        if self.undo.last().is_some_and(|last| last.text == snap.text) {
            return;
        }
        self.undo.push(snap);
        if self.undo.len() > HISTORY {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn restore(&mut self, snap: Snap) {
        self.fill(&snap.text);
        self.row = snap.row.min(self.lines.len() - 1);
        self.lines[self.row].place(snap.caret);
    }

    fn step(&mut self, back: bool) {
        self.typed_at = None;
        let current = self.snap();
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        // A step that holds the text as it is now is the mark of an edit that changed nothing.
        while from.last().is_some_and(|last| last.text == current.text) {
            from.pop();
        }
        if let Some(snap) = from.pop() {
            to.push(current);
            self.restore(snap);
        }
    }

    // Keys

    fn split(&mut self) {
        if self.lines.len() >= LINES {
            return;
        }
        let line = &mut self.lines[self.row];
        // Typing over a selection replaces it; so does Enter.
        line.insert("");
        let caret = line.caret();
        let text = line.text().to_string();
        let at = text.char_indices().nth(caret).map_or(text.len(), |(byte, _)| byte);
        line.set(text[..at].to_string());
        let mut rest = self.line(&text[at..]);
        rest.place(0);
        self.lines.insert(self.row + 1, rest);
        self.row += 1;
    }

    /// Joins line `row` to the one above it; the caret stays where they met.
    fn join(&mut self, row: usize) {
        if row == 0 || row >= self.lines.len() {
            return;
        }
        let below = self.lines.remove(row);
        let above = &mut self.lines[row - 1];
        let met = above.count();
        above.set(format!("{}{}", above.text(), below.text()));
        above.place(met);
        self.row = row - 1;
    }

    fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\t', "  ");
        let mut pieces: Vec<&str> = text.split('\n').collect();
        // What was copied with its line end pastes as lines, without an empty one after them.
        if pieces.len() > 1 && pieces.last().is_some_and(|p| p.is_empty()) {
            pieces.pop();
        }
        let Some((first, rest)) = pieces.split_first() else { return };
        self.lines[self.row].insert(first);
        for piece in rest {
            self.split();
            self.lines[self.row].insert(piece);
        }
    }

    fn clear(&mut self) {
        self.lines = vec![self.line("")];
        self.row = 0;
        self.all = false;
    }

    /// Applies a key press.
    pub fn key(&mut self, event: &KeyDownEvent, cx: &mut App) -> Did {
        let k = &event.keystroke;
        let command = k.modifiers.control || k.modifiers.platform;
        let shift = k.modifiers.shift;
        let key = k.key.as_str();
        let typed = k.key_char.as_deref().is_some_and(|c| !c.is_empty() && !c.chars().any(char::is_control));

        // With everything selected, a key acts on the whole query.
        if self.all {
            match key {
                "c" if command => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text()));
                    return Did::Moved;
                }
                "x" if command => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text()));
                    self.record(false);
                    self.clear();
                    return Did::Edited;
                }
                "a" if command => return Did::Moved,
                "backspace" | "delete" => {
                    self.record(false);
                    self.clear();
                    return Did::Edited;
                }
                _ if (command && key == "v") || (!command && (typed || key == "space" || key == "enter")) => {
                    self.record(false);
                    self.clear();
                }
                _ => self.focus_row(self.row),
            }
        }

        let last = self.lines.len() - 1;
        let (caret, count, selected) = {
            let line = &self.lines[self.row];
            (line.caret(), line.count(), line.has_selection())
        };
        match key {
            "escape" => return Did::Escape,
            // Run query, toggle comment: the window's shortcuts.
            "enter" if command => return Did::Pass,
            "enter" => {
                self.record(false);
                self.split();
                return Did::Edited;
            }
            "a" if command => {
                self.lines.iter_mut().for_each(LineEdit::select_all);
                self.all = true;
                return Did::Moved;
            }
            "z" if command && shift => {
                self.step(false);
                return Did::Edited;
            }
            "z" if command => {
                self.step(true);
                return Did::Edited;
            }
            "y" if command => {
                self.step(false);
                return Did::Edited;
            }
            "v" if command => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.record(false);
                    self.paste(&text);
                }
                return Did::Edited;
            }
            "up" | "down" if !command => {
                let to = if key == "up" { self.row.checked_sub(1) } else { Some(self.row + 1).filter(|row| *row <= last) };
                match to {
                    Some(row) => {
                        self.focus_row(row);
                        self.lines[row].place(caret);
                    }
                    // Past the first or last line the caret goes to its end, as in an editor.
                    None => self.lines[self.row].place(if key == "up" { 0 } else { count }),
                }
                return Did::Moved;
            }
            "left" if caret == 0 && !selected && !shift && self.row > 0 => {
                self.focus_row(self.row - 1);
                let end = self.lines[self.row].count();
                self.lines[self.row].place(end);
                return Did::Moved;
            }
            "right" if caret == count && !selected && !shift && self.row < last => {
                self.focus_row(self.row + 1);
                self.lines[self.row].place(0);
                return Did::Moved;
            }
            "backspace" if caret == 0 && !selected && self.row > 0 => {
                self.record(false);
                self.join(self.row);
                return Did::Edited;
            }
            "delete" if caret == count && !selected && self.row < last => {
                self.record(false);
                self.join(self.row + 1);
                return Did::Edited;
            }
            _ => {}
        }

        // The rest is the line's own. What it would change is remembered first.
        let edits = !command && (typed || matches!(key, "space" | "backspace" | "delete")) || (command && key == "x");
        if edits {
            self.record(!command && (typed || key == "space") && !selected);
        }
        match self.lines[self.row].key(key, k.key_char.as_deref(), command, shift) {
            Key::Pass | Key::Enter | Key::Paste => Did::Pass,
            Key::Escape => Did::Escape,
            Key::Moved => Did::Moved,
            Key::Edited => Did::Edited,
            Key::Copy(text) => {
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                Did::Moved
            }
            Key::Cut(text) => {
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                Did::Edited
            }
        }
    }
}
