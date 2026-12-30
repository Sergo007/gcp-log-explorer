//! The query editor: a text area of several lines, each a [`LineEdit`] (the one-line field every
//! input shares). Enter splits a line, Backspace at a line's start joins it to the one above, the
//! arrows move between lines, a paste keeps its lines, and Cmd/Ctrl-/ comments lines out with
//! LQL's `--`.
//!
//! A selection may run over several lines: by a drag, by Shift with the arrows, by Cmd/Ctrl-A.
//! Inside one line it is the line's own; over several the editor holds its other end (`anchor`)
//! and gives each line the part it shows. Undo is the editor's: it steps back through the whole
//! text.

use crate::line_edit::{Key, LineEdit};
use gpui::{App, ClipboardItem, FocusHandle, KeyDownEvent};
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

/// The longest line.
const LINE: usize = 4000;
/// The longest query.
const LINES: usize = 200;
/// Typing that pauses for less than this undoes as one step.
const RUN: Duration = Duration::from_millis(700);
const HISTORY: usize = 200;

/// A place in the text: the line, and the character in it.
pub type Pos = (usize, usize);

struct Snap {
    text: String,
    row: usize,
    caret: usize,
}

/// The editor with its place in the window's focus.
pub struct QueryEdit {
    text: Text,
    pub focus: FocusHandle,
}

impl QueryEdit {
    pub fn new(text: &str, focus: FocusHandle) -> Self {
        QueryEdit { text: Text::new(text), focus }
    }

    /// Applies a key press.
    pub fn key(&mut self, event: &KeyDownEvent, cx: &mut App) -> Did {
        let k = &event.keystroke;
        let command = k.modifiers.control || k.modifiers.platform;
        let mut copied = None;
        let clipboard = cx.read_from_clipboard().and_then(|c| c.text());
        let did = self.text.press(&k.key, k.key_char.as_deref(), command, k.modifiers.shift, clipboard, &mut copied);
        if let Some(text) = copied.filter(|text: &String| !text.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        did
    }
}

impl Deref for QueryEdit {
    type Target = Text;
    fn deref(&self) -> &Text {
        &self.text
    }
}

impl DerefMut for QueryEdit {
    fn deref_mut(&mut self) -> &mut Text {
        &mut self.text
    }
}

/// The editor's text and what the keyboard and the mouse do to it.
pub struct Text {
    pub lines: Vec<LineEdit>,
    /// The line the caret is in.
    pub row: usize,
    /// The other end of a selection that runs over several lines.
    anchor: Option<Pos>,
    /// Where a drag began, while it is on.
    drag: Option<Pos>,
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

impl Text {
    pub fn new(text: &str) -> Self {
        let mut edit = Text {
            lines: Vec::new(),
            row: 0,
            anchor: None,
            drag: None,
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
        self.anchor = None;
        self.drag = None;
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
        self.anchor = None;
        for (index, line) in self.lines.iter_mut().enumerate() {
            if index != self.row {
                line.deselect();
            }
        }
    }

    // The selection

    fn caret(&self) -> Pos {
        (self.row, self.lines[self.row].caret())
    }

    /// The end of the selection the caret is not at; the caret when nothing is selected.
    fn anchor(&self) -> Pos {
        self.anchor.unwrap_or((self.row, self.lines[self.row].anchor()))
    }

    /// The selection over several lines, from its first place to its last.
    fn span(&self) -> Option<(Pos, Pos)> {
        let (anchor, caret) = (self.anchor?, self.caret());
        Some((anchor.min(caret), anchor.max(caret)))
    }

    fn end(&self) -> Pos {
        let last = self.lines.len() - 1;
        (last, self.lines[last].count())
    }

    /// Selects from `anchor` to `caret`, where the caret then is. Each line shows its part.
    pub fn select(&mut self, anchor: Pos, caret: Pos) {
        let last = self.lines.len() - 1;
        let clamp = |(row, at): Pos, lines: &[LineEdit]| {
            let row = row.min(last);
            (row, at.min(lines[row].count()))
        };
        let (anchor, caret) = (clamp(anchor, &self.lines), clamp(caret, &self.lines));
        self.row = caret.0;
        self.anchor = (anchor.0 != caret.0).then_some(anchor);
        let (from, to) = (anchor.min(caret), anchor.max(caret));
        for (row, line) in self.lines.iter_mut().enumerate() {
            let count = line.count();
            // The part of this line inside the selection.
            let (lo, hi) = match row {
                _ if row < from.0 || row > to.0 => {
                    line.deselect();
                    continue;
                }
                _ if from.0 == to.0 => (from.1, to.1),
                _ if row == from.0 => (from.1, count),
                _ if row == to.0 => (0, to.1),
                _ => (0, count),
            };
            // The caret's line has its caret at the caret; the others only show their part.
            if row == caret.0 && caret == from { line.select(hi, lo) } else { line.select(lo, hi) }
        }
    }

    /// The text selected over several lines.
    fn selected(&self) -> Option<String> {
        let (from, to) = self.span()?;
        let mut out: Vec<String> = Vec::new();
        for row in from.0..=to.0 {
            let text = self.lines[row].text();
            let lo = if row == from.0 { from.1 } else { 0 };
            let hi = if row == to.0 { to.1 } else { usize::MAX };
            out.push(text.chars().take(hi).skip(lo).collect());
        }
        Some(out.join("\n"))
    }

    /// Takes out what is selected over several lines; the caret stays where it was.
    fn delete_selected(&mut self) -> bool {
        let Some((from, to)) = self.span() else { return false };
        let head: String = self.lines[from.0].text().chars().take(from.1).collect();
        let tail: String = self.lines[to.0].text().chars().skip(to.1).collect();
        self.lines.drain(from.0 + 1..=to.0);
        self.lines[from.0].set(format!("{head}{tail}"));
        self.lines[from.0].place(from.1);
        self.focus_row(from.0);
        true
    }

    /// Shift with a key that moves the caret: the selection follows it, over lines too.
    fn extend(&mut self, key: &str, command: bool) {
        let anchor = self.anchor();
        let (row, at) = self.caret();
        let last = self.lines.len() - 1;
        let count = |row: usize| self.lines[row].count();
        let to = match key {
            "left" if at == 0 && row > 0 => (row - 1, count(row - 1)),
            "right" if at == count(row) && row < last => (row + 1, 0),
            "up" if row > 0 => (row - 1, at.min(count(row - 1))),
            "up" => (0, 0),
            "down" if row < last => (row + 1, at.min(count(row + 1))),
            "down" => (row, count(row)),
            // Within the line the caret moves as the line moves it: by a character, a word, to an end.
            _ => {
                let line = &mut self.lines[row];
                line.place(at);
                line.key(key, None, command, false);
                (row, line.caret())
            }
        };
        self.select(anchor, to);
    }

    // The mouse

    /// A press on line `row` at character `at`: puts the caret there (Shift selects up to
    /// there), a double press selects the word and a triple one the line.
    pub fn press_at(&mut self, row: usize, at: usize, clicks: usize, shift: bool) {
        let row = row.min(self.lines.len() - 1);
        match clicks {
            1 => {
                let from = if shift { self.anchor() } else { (row, at) };
                self.select(from, (row, at));
                self.drag = Some(from);
            }
            2 => {
                self.focus_row(row);
                self.lines[row].select_word(at);
                self.drag = None;
            }
            _ => {
                self.select((row, 0), (row, usize::MAX));
                self.drag = None;
            }
        }
    }

    /// The mouse moved over line `row` at character `at`, with its button held or not.
    pub fn drag_to(&mut self, row: usize, at: usize, held: bool) -> bool {
        match self.drag.filter(|_| held) {
            Some(from) => {
                self.select(from, (row, at));
                true
            }
            None => {
                self.drag = None;
                false
            }
        }
    }

    /// Comments the caret's line out, or back in; with several lines selected, each of them
    /// (all out, unless all are out already).
    pub fn toggle_comment(&mut self) {
        self.record(false);
        let rows = self.span().map_or(self.row..=self.row, |(from, to)| from.0..=to.0);
        let out = |line: &LineEdit| line.text().trim_start().starts_with("--");
        let uncomment = self.lines[rows.clone()].iter().all(out);
        let caret = self.lines[self.row].caret();
        let mut moved = 0isize;
        for row in rows {
            let line = &mut self.lines[row];
            let text = line.text().to_string();
            let indent = text.len() - text.trim_start().len();
            let (new, shift) = match text[indent..].strip_prefix("--") {
                Some(rest) if uncomment => {
                    let rest = rest.strip_prefix(' ').unwrap_or(rest);
                    (format!("{}{rest}", &text[..indent]), -((text.len() - indent - rest.len()) as isize))
                }
                // Already out, or nothing to comment.
                Some(_) => continue,
                None if text.trim().is_empty() => continue,
                None => (format!("{}-- {}", &text[..indent], &text[indent..]), 3),
            };
            line.set(new);
            if row == self.row {
                moved = shift;
            }
        }
        self.focus_row(self.row);
        self.lines[self.row].place(caret.saturating_add_signed(moved));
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

    /// Applies a key press. `clipboard` is what a paste would insert; what a copy or a cut takes
    /// goes to `copied`.
    pub fn press(&mut self, key: &str, key_char: Option<&str>, command: bool, shift: bool, clipboard: Option<String>, copied: &mut Option<String>) -> Did {
        let typed = key_char.is_some_and(|c| !c.is_empty() && !c.chars().any(char::is_control));
        let moves = matches!(key, "left" | "right" | "up" | "down" | "home" | "end");
        if shift && moves {
            self.extend(key, command);
            return Did::Moved;
        }
        if key == "a" && command {
            self.select((0, 0), self.end());
            return Did::Moved;
        }

        // A selection over several lines: a key acts on all of it.
        let mut replaced = false;
        if let Some((from, to)) = self.span() {
            match key {
                "c" if command => {
                    *copied = self.selected();
                    return Did::Moved;
                }
                "x" if command => {
                    *copied = self.selected();
                    self.record(false);
                    self.delete_selected();
                    return Did::Edited;
                }
                "backspace" | "delete" => {
                    self.record(false);
                    self.delete_selected();
                    return Did::Edited;
                }
                // The caret leaves the selection at the end it moves towards.
                "left" | "right" if !command => {
                    let at = if key == "left" { from } else { to };
                    self.select(at, at);
                    return Did::Moved;
                }
                _ if moves => {
                    let at = self.caret();
                    self.select(at, at);
                }
                // Typing, Enter and a paste replace what is selected.
                _ if (command && key == "v" && clipboard.is_some()) || (!command && (typed || key == "space" || key == "enter")) => {
                    self.record(false);
                    self.delete_selected();
                    replaced = true;
                }
                // Undo and the window's shortcuts leave the selection to what they do.
                _ if command || key == "escape" => {}
                _ => return Did::Pass,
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
                if !replaced {
                    self.record(false);
                }
                self.split();
                return Did::Edited;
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
                if let Some(text) = clipboard {
                    if !replaced {
                        self.record(false);
                    }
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
            "left" if caret == 0 && !selected && self.row > 0 => {
                self.focus_row(self.row - 1);
                let end = self.lines[self.row].count();
                self.lines[self.row].place(end);
                return Did::Moved;
            }
            "right" if caret == count && !selected && self.row < last => {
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
        // What replaced a selection undoes with it, in one step.
        if edits && !replaced {
            self.record(!command && (typed || key == "space") && !selected);
        }
        match self.lines[self.row].key(key, key_char, command, shift) {
            Key::Pass | Key::Enter | Key::Paste => Did::Pass,
            Key::Escape => Did::Escape,
            Key::Moved => Did::Moved,
            Key::Edited => Did::Edited,
            Key::Copy(text) => {
                *copied = Some(text);
                Did::Moved
            }
            Key::Cut(text) => {
                *copied = Some(text);
                Did::Edited
            }
        }
    }
}

/// What a piece of a query line is, for its colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Token {
    /// A field path, a function's name, the space between.
    Plain,
    Comment,
    Str,
    Num,
    /// `AND`, `OR`, `NOT`, and a value written without quotes (`ERROR`, `true`).
    Word,
    /// A comparison, a bracket, the `-` that negates.
    Op,
}

/// A query line as runs of one kind each: the kind, and the character the run ends before.
pub fn tokens(line: &str) -> Vec<(usize, Token)> {
    let chars: Vec<char> = line.chars().collect();
    let compares = |c: char| "=!<>:~".contains(c);
    let mut out: Vec<(usize, Token)> = Vec::new();
    let mut push = |end: usize, token: Token| match out.last_mut() {
        Some(last) if last.1 == token => last.0 = end,
        _ => out.push((end, token)),
    };
    // After a comparison comes its value.
    let mut value = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            push(i, Token::Plain);
        } else if c == '-' && chars.get(i + 1) == Some(&'-') {
            push(chars.len(), Token::Comment);
            break;
        } else if c == '"' {
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                i += if chars[i] == '\\' { 2 } else { 1 };
            }
            i = (i + 1).min(chars.len());
            push(i, Token::Str);
            value = false;
        } else if matches!(c, '(' | ')' | ',') || (c == '-' && !value) {
            i += 1;
            push(i, Token::Op);
        } else if compares(c) {
            while i < chars.len() && compares(chars[i]) {
                i += 1;
            }
            push(i, Token::Op);
            value = true;
        } else {
            let from = i;
            while i < chars.len() && !(chars[i].is_whitespace() || compares(chars[i]) || matches!(chars[i], '"' | '(' | ')' | ',')) {
                i += 1;
            }
            let word: String = chars[from..i].iter().collect();
            let token = match word.as_str() {
                "AND" | "OR" | "NOT" => Token::Word,
                _ if word.parse::<f64>().is_ok() => Token::Num,
                _ if value => Token::Word,
                _ => Token::Plain,
            };
            push(i, token);
            value = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_split_into_its_tokens() {
        use Token::*;
        assert_eq!(tokens(r#"resource.type = "a \" b" -- c"#), [(14, Plain), (15, Op), (16, Plain), (24, Str), (25, Plain), (29, Comment)]);
        assert_eq!(tokens("severity>=ERROR AND -a.b:5"), [(8, Plain), (10, Op), (15, Word), (16, Plain), (19, Word), (20, Plain), (21, Op), (24, Plain), (25, Op), (26, Num)]);
        assert_eq!(tokens("  -- x=1"), [(2, Plain), (8, Comment)]);
        assert_eq!(tokens("x=-5 \"open"), [(1, Plain), (2, Op), (4, Num), (5, Plain), (10, Str)]);
    }

    fn press(edit: &mut Text, key: &str, command: bool, shift: bool) -> Option<String> {
        let mut copied = None;
        let typed = (key.chars().count() == 1 && !command).then_some(key);
        edit.press(key, typed, command, shift, Some("P\nQ".into()), &mut copied);
        copied
    }

    #[test]
    fn shift_and_the_arrows_select_over_lines() {
        let mut edit = Text::new("one\ntwo\nthree");
        edit.select((0, 1), (0, 1));
        press(&mut edit, "down", false, true);
        press(&mut edit, "down", false, true);
        press(&mut edit, "right", false, true);
        assert_eq!(press(&mut edit, "c", true, false).as_deref(), Some("ne\ntwo\nth"));
        // Back up into the first line: the selection shrinks, then turns round.
        press(&mut edit, "up", false, true);
        press(&mut edit, "up", false, true);
        assert_eq!(edit.span(), None);
        press(&mut edit, "home", false, true);
        assert_eq!(press(&mut edit, "c", true, false).as_deref(), Some("o"));
        // Shift-Right at a line's end goes on into the next line.
        edit.select((0, 3), (0, 3));
        press(&mut edit, "right", false, true);
        press(&mut edit, "right", false, true);
        assert_eq!(press(&mut edit, "c", true, false).as_deref(), Some("\nt"));
    }

    #[test]
    fn a_selection_over_lines_is_replaced_cut_and_left() {
        let mut edit = Text::new("one\ntwo\nthree");
        edit.select((0, 2), (2, 2));
        press(&mut edit, "x", false, false);
        assert_eq!(edit.text(), "onxree");
        assert_eq!(edit.caret(), (0, 3));
        press(&mut edit, "z", true, false);
        assert_eq!(edit.text(), "one\ntwo\nthree");

        edit.select((2, 2), (0, 2));
        assert_eq!(press(&mut edit, "x", true, false).as_deref(), Some("e\ntwo\nth"));
        assert_eq!(edit.text(), "onree");

        let mut edit = Text::new("one\ntwo\nthree");
        edit.select((0, 1), (1, 1));
        press(&mut edit, "v", true, false);
        assert_eq!(edit.text(), "oP\nQwo\nthree");

        let mut edit = Text::new("one\ntwo\nthree");
        edit.select((0, 1), (2, 1));
        press(&mut edit, "backspace", false, false);
        assert_eq!(edit.text(), "ohree");

        let mut edit = Text::new("one\ntwo\nthree");
        edit.select((0, 1), (2, 1));
        press(&mut edit, "right", false, false);
        assert_eq!((edit.span(), edit.caret()), (None, (2, 1)));
        edit.select((0, 1), (2, 1));
        press(&mut edit, "left", false, false);
        assert_eq!((edit.span(), edit.caret()), (None, (0, 1)));
    }

    #[test]
    fn everything_is_selected_and_a_drag_selects() {
        let mut edit = Text::new("one\ntwo");
        press(&mut edit, "a", true, false);
        assert_eq!(press(&mut edit, "c", true, false).as_deref(), Some("one\ntwo"));
        press(&mut edit, "enter", false, false);
        assert_eq!(edit.text(), "\n");

        let mut edit = Text::new("one\ntwo\nthree");
        edit.press_at(2, 3, 1, false);
        assert!(edit.drag_to(0, 1, true));
        assert_eq!(edit.selected().as_deref(), Some("ne\ntwo\nthr"));
        assert_eq!(edit.caret(), (0, 1));
        assert!(edit.drag_to(2, 4, true));
        assert_eq!(edit.span(), None);
        assert!(!edit.drag_to(1, 0, false));
        // Shift with a press selects from where the caret was.
        edit.press_at(0, 0, 1, false);
        edit.press_at(1, 2, 1, true);
        assert_eq!(edit.selected().as_deref(), Some("one\ntw"));
        // A triple press takes the line.
        edit.press_at(1, 1, 3, false);
        assert_eq!(press(&mut edit, "c", true, false).as_deref(), Some("two"));
    }

    #[test]
    fn the_selected_lines_are_commented_out_together() {
        let mut edit = Text::new("a=1\n-- b=2\nc=3");
        edit.select((0, 1), (1, 2));
        edit.toggle_comment();
        assert_eq!(edit.text(), "-- a=1\n-- b=2\nc=3");
        edit.select((0, 0), (1, 0));
        edit.toggle_comment();
        assert_eq!(edit.text(), "a=1\nb=2\nc=3");
        edit.toggle_comment();
        assert_eq!(edit.text(), "a=1\n-- b=2\nc=3");
    }
}
