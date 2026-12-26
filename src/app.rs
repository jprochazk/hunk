use std::{collections::BTreeMap, fmt::Write};

use crossterm::event::{Event, KeyCode::*, KeyModifiers as Mods};
use hunk::{Hunk, Patch};
use unicode_segmentation::UnicodeSegmentation;

use crate::{github::Pull, review::Reviews, syntax::Syntax, tree::Tree};

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Position {
    pub file: usize,
    pub hunk: usize,
    pub line: usize,
}

impl Position {
    pub fn offset(mut self, hunks: &[Hunk], reviews: &Reviews, mut delta: isize) -> Self {
        let length = |index: usize| {
            if reviews.folded(self.file, index) {
                1
            } else {
                hunks[index].rows.len()
            }
        };
        while self.hunk < hunks.len() {
            let count = length(self.hunk);
            let below = count.saturating_sub(self.line + 1);
            if delta < -(self.line as isize) && self.hunk > 0 {
                delta += self.line as isize + 1;
                self.hunk -= 1;
                self.line = length(self.hunk).saturating_sub(1);
            } else if delta > below as isize && self.hunk + 1 < hunks.len() {
                delta -= below as isize + 1;
                self.hunk += 1;
                self.line = 0;
            } else {
                self.line = shift(self.line, delta, count);
                break;
            }
        }
        self
    }
}

#[derive(Default)]
pub struct View {
    pub top: Position,
    pub left: usize,
    pub height: usize,
}

pub struct Comment {
    pub last: usize,
    pub text: String,
}

#[derive(Clone)]
pub enum Prompt {
    Filter(String),
    Search,
    Comment(Position, usize),
}

pub struct Editor {
    pub kind: Prompt,
    pub text: String,
    pub cursor: usize,
}

impl Editor {
    fn new(kind: Prompt, text: &str) -> Self {
        Self {
            kind,
            text: text.to_owned(),
            cursor: text.len(),
        }
    }

    fn insert(&mut self, value: &str) {
        self.text.insert_str(self.cursor, value);
        self.cursor += value.len();
    }

    fn left(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn right(&self) -> usize {
        self.cursor
            + self.text[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }
}

#[derive(Default)]
pub struct App {
    pub patch: Patch,
    pub syntax: Syntax,
    pub position: Position,
    pub view: View,
    pub tree: Tree,
    pub sidebar: bool,
    pub anchor: Option<usize>,
    pub comments: BTreeMap<Position, Comment>,
    pub reviews: Reviews,
    pub editor: Option<Editor>,
    pub search: String,
    pub status: String,
    pub failure: Option<String>,
    pub loading: bool,
    pub discard: bool,
    pub pulls: Option<Vec<Pull>>,
    pub selected: usize,
    pub picker_top: usize,
    pub pr: bool,
    pub info: Option<String>,
    pub overlay: Option<Overlay>,
    pub scroll: usize,
}

pub enum Overlay {
    Help,
    Info,
}

pub enum Action {
    Stay,
    Quit,
    Open(Pull),
}

fn shift(value: usize, delta: isize, length: usize) -> usize {
    value
        .saturating_add_signed(delta)
        .min(length.saturating_sub(1))
}

impl App {
    pub fn feed(&mut self, bytes: &[u8]) {
        let count = self.patch.files.len();
        let name = self
            .patch
            .files
            .last()
            .filter(|file| file.hunks.is_empty())
            .map(|file| file.path.clone());
        self.patch.feed(bytes);
        self.reviews.sync(&self.patch, false);
        if count != self.patch.files.len()
            || name.is_some_and(|name| self.patch.files.last().unwrap().path != name)
        {
            self.tree.dirty = true;
        }
    }

    pub fn current(&self) -> Option<&Hunk> {
        self.patch
            .files
            .get(self.position.file)?
            .hunks
            .get(self.position.hunk)
    }

    pub fn file_reviewed(&self, file: usize) -> bool {
        let total = self.patch.files[file].hunks.len().max(1);
        self.reviews.count(file, total) == total
    }

    fn toggle_file(&mut self, file: usize) {
        self.reviews
            .toggle_file(file, self.patch.files[file].hunks.len().max(1));
    }

    pub fn folded(&self) -> bool {
        self.reviews.folded(self.position.file, self.position.hunk)
    }

    pub fn comment(&self, pos: Position) -> Option<(Position, &Comment)> {
        let (&start, note) = self.comments.range(..=pos).next_back()?;
        (start.file == pos.file && start.hunk == pos.hunk && pos.line <= note.last)
            .then_some((start, note))
    }

    pub fn markdown(&self) -> String {
        let mut output = String::new();
        for (start, note) in &self.comments {
            let file = &self.patch.files[start.file];
            let rows = &file.hunks[start.hunk].rows;
            let (side, first) = rows[start.line].location();
            let (_, last) = rows[note.last].location();
            let range = if first == last {
                first.to_string()
            } else {
                format!("{first}-{last}")
            };
            if !output.is_empty() {
                output.push('\n');
            }
            writeln!(output, "## {}:{range} ({side})\n{}", file.path, note.text).unwrap();
        }
        output
    }

    fn focus(&mut self, position: Position) {
        self.position = position;
        self.view.top = position;
        self.view.left = 0;
        self.anchor = None;
        self.sidebar = false;
        if let Some(index) = self.tree.index(position.file) {
            self.tree.cursor = index;
        }
    }

    fn move_by(&mut self, delta: isize) {
        if self.overlay.is_some() {
            self.scroll = self.scroll.saturating_add_signed(delta);
        } else if let Some(list) = &self.pulls {
            self.selected = shift(self.selected, delta, list.len());
        } else if self.sidebar {
            self.tree.cursor = shift(self.tree.cursor, delta, self.tree.entries.len());
        } else if let Some(file) = self.patch.files.get(self.position.file) {
            let next = self.position.offset(&file.hunks, &self.reviews, delta);
            if next.hunk != self.position.hunk {
                self.anchor = None;
            }
            self.position = next;
        }
    }

    fn step_hunk(&mut self, delta: isize) {
        let Some(file) = self.patch.files.get(self.position.file) else {
            return;
        };
        let hunk = shift(self.position.hunk, delta, file.hunks.len());
        if hunk != self.position.hunk {
            self.focus(Position {
                hunk,
                line: 0,
                ..self.position
            });
        }
    }

    fn step_file(&mut self, forward: bool) {
        if !self.search.is_empty() {
            self.find(forward, false);
            return;
        }
        let entries = &self.tree.entries;
        let current = if self.sidebar {
            entries.get(self.tree.cursor).map(|_| self.tree.cursor)
        } else {
            self.tree.index(self.position.file)
        };
        let next = if forward {
            let start = current.map_or(0, |index| index + 1);
            entries[start..].iter().find_map(|entry| entry.file)
        } else {
            let end = current.unwrap_or(entries.len());
            entries[..end].iter().rev().find_map(|entry| entry.file)
        };
        if let Some(file) = next {
            self.focus(Position {
                file,
                ..Position::default()
            });
        }
    }

    fn find(&mut self, forward: bool, include: bool) {
        if self.search.is_empty() {
            return;
        }
        let mut wrapped = None;
        let mut found = None;
        'files: for (file, change) in self.patch.files.iter().enumerate() {
            if !self.tree.matches(&change.path) {
                continue;
            }
            for (hunk, chunk) in change.hunks.iter().enumerate() {
                for (line, row) in chunk.rows.iter().enumerate() {
                    let pos = Position { file, hunk, line };
                    if !self.patch.text(row).contains(&self.search) {
                        continue;
                    }
                    if forward {
                        if pos > self.position || include && pos == self.position {
                            found = Some(pos);
                            break 'files;
                        }
                        wrapped.get_or_insert(pos);
                    } else if pos < self.position {
                        found = Some(pos);
                    } else {
                        wrapped = Some(pos);
                    }
                }
            }
        }
        if let Some(position) = found.or(wrapped) {
            self.reviews.fold(position.file, position.hunk, false);
            self.focus(position);
        } else {
            self.status = format!("No match for {}", self.search);
            self.search.clear();
        }
    }

    fn edit_comment(&mut self) {
        let mut start = self.position;
        let mut last = start.line;
        if let Some(anchor) = self.anchor {
            last = last.max(anchor);
            start.line = start.line.min(anchor);
        }
        let Some(rows) = self
            .current()
            .and_then(|hunk| hunk.rows.get(start.line..=last))
        else {
            return;
        };
        if let Some((pos, note)) = self.comment(start) {
            if self.anchor.is_some() && (pos != start || note.last != last) {
                self.status = "The selection overlaps a comment.".into();
                return;
            }
            self.editor = Some(Editor::new(Prompt::Comment(pos, note.last), &note.text));
        } else if rows
            .iter()
            .any(|row| row.location().0 != rows[0].location().0)
        {
            self.status = "Select lines on the same side of the diff.".into();
        } else if self
            .comments
            .range(
                start..=Position {
                    line: last,
                    ..start
                },
            )
            .next()
            .is_some()
        {
            self.status = "The selection overlaps a comment.".into();
        } else {
            self.editor = Some(Editor::new(Prompt::Comment(start, last), ""));
        }
    }

    fn input(&mut self, event: Event) {
        let mut editor = self.editor.take().unwrap();
        let multiline = matches!(editor.kind, Prompt::Comment(..));
        match event {
            Event::Paste(value) => {
                let text = value.replace("\r\n", "\n").replace('\r', "\n");
                editor.insert(&if multiline {
                    text
                } else {
                    text.replace('\n', " ")
                });
            }
            Event::Key(key) => {
                let ctrl = key.modifiers.contains(Mods::CONTROL);
                match key.code {
                    Esc | Char('c') if ctrl || key.code == Esc => {
                        if let Prompt::Filter(old) = editor.kind {
                            self.tree.set_filter(if ctrl { &old } else { "" });
                        }
                        return;
                    }
                    Char('u') if ctrl => {
                        editor.text.clear();
                        editor.cursor = 0;
                    }
                    Char('n') if ctrl && multiline => editor.insert("\n"),
                    Enter if multiline && key.modifiers.contains(Mods::SHIFT) => {
                        editor.insert("\n")
                    }
                    Enter => {
                        match editor.kind {
                            Prompt::Filter(_) => {}
                            Prompt::Search => {
                                self.search = editor.text;
                                self.find(true, true);
                            }
                            Prompt::Comment(start, last) => {
                                if !editor.text.trim().is_empty() {
                                    self.comments.insert(
                                        start,
                                        Comment {
                                            last,
                                            text: editor.text,
                                        },
                                    );
                                    self.anchor = None;
                                }
                            }
                        }
                        return;
                    }
                    Left => editor.cursor = editor.left(),
                    Right => editor.cursor = editor.right(),
                    Home => editor.cursor = 0,
                    End => editor.cursor = editor.text.len(),
                    Backspace => {
                        let previous = editor.left();
                        editor.text.drain(previous..editor.cursor);
                        editor.cursor = previous;
                    }
                    Delete => {
                        editor.text.drain(editor.cursor..editor.right());
                    }
                    Char(ch) if !ctrl => editor.insert(&ch.to_string()),
                    _ => {}
                }
            }
            _ => {}
        }
        if matches!(editor.kind, Prompt::Filter(_)) && editor.text != self.tree.filter {
            self.tree.set_filter(&editor.text);
        }
        self.editor = Some(editor);
    }

    pub fn handle(&mut self, event: Event) -> Action {
        self.tree.sync(&self.patch.files, self.position.file);
        if self.editor.is_some() {
            self.input(event);
            return Action::Stay;
        }
        let Event::Key(key) = event else {
            return Action::Stay;
        };
        self.status.clear();
        if self.discard {
            self.discard = false;
            if key.code == Char('y') {
                self.comments.clear();
                return Action::Quit;
            }
            return Action::Stay;
        }
        if key.modifiers.contains(Mods::CONTROL) {
            if key.code == Char('c') {
                self.anchor = None;
                self.overlay = None;
            }
            return Action::Stay;
        }
        let half = (self.view.height / 2).max(1) as isize;
        match key.code {
            Char('j') | Down => self.move_by(1),
            Char('k') | Up => self.move_by(-1),
            Char('d') | PageDown => self.move_by(half),
            Char('u') | PageUp => self.move_by(-half),
            Char('g') | Home => self.move_by(-isize::MAX),
            Char('G') | End => self.move_by(isize::MAX),
            _ if self.overlay.is_some() => {
                if matches!(key.code, Esc | Char('q' | 'i' | '?')) {
                    self.overlay = None;
                }
            }
            Char('q') => return Action::Quit,
            Char('Q') => self.discard = true,
            Char('?') => {
                self.overlay = Some(Overlay::Help);
                self.scroll = 0;
            }
            _ if self.pulls.is_some() => {
                if matches!(key.code, Enter | Char('l'))
                    && let Some(pull) = self.pulls.as_ref().unwrap().get(self.selected)
                {
                    return Action::Open(pull.clone());
                }
            }
            Char('i') if self.pr => {
                self.overlay = Some(Overlay::Info);
                self.scroll = 0;
            }
            Char('f' | '/') => {
                self.sidebar = true;
                self.editor = Some(Editor::new(
                    Prompt::Filter(self.tree.filter.clone()),
                    &self.tree.filter,
                ));
            }
            Char('s') => {
                self.search.clear();
                self.editor = Some(Editor::new(Prompt::Search, ""));
            }
            Char('n') => self.step_file(true),
            Char('N') => self.step_file(false),
            Char(']') => self.step_hunk(1),
            Char('[') => self.step_hunk(-1),
            Tab => self.sidebar = !self.sidebar,
            Esc => {
                self.search.clear();
                if self.sidebar {
                    if !self.tree.filter.is_empty() {
                        self.tree.set_filter("");
                    }
                } else {
                    self.anchor = None;
                }
            }
            Char('h') | Left if !self.sidebar => self.sidebar = true,
            _ if self.sidebar => {
                let closing = match key.code {
                    Char('h') | Left => Some(true),
                    Char('l') | Right => Some(false),
                    Char('v') | Enter => None,
                    _ => return Action::Stay,
                };
                if let Some(file) = self.tree.toggle(closing) {
                    if key.code == Char('v') {
                        self.toggle_file(file);
                    } else if file == self.position.file {
                        self.sidebar = false;
                    } else {
                        self.focus(Position {
                            file,
                            ..Position::default()
                        });
                    }
                }
            }
            Char('>') => self.view.left = self.view.left.saturating_add(8),
            Char('<') => self.view.left = self.view.left.saturating_sub(8),
            Char('0') => self.view.left = 0,
            Char('v') if !self.patch.files.is_empty() => self.toggle_file(self.position.file),
            Char('r') if self.current().is_some() => {
                self.reviews
                    .toggle_hunk(self.position.file, self.position.hunk);
            }
            Char(' ') if self.current().is_some() => {
                self.reviews
                    .fold(self.position.file, self.position.hunk, !self.folded());
                self.position.line = 0;
                self.anchor = None;
            }
            Char('c' | 'V' | 'x') if self.folded() => {
                self.status = "Press Space to expand this hunk.".into();
            }
            Char('V') => self.anchor = self.anchor.is_none().then_some(self.position.line),
            Char('c') => self.edit_comment(),
            Char('x') => {
                if let Some((pos, _)) = self.comment(self.position) {
                    self.comments.remove(&pos);
                }
            }
            _ => {}
        }
        if self.loading && !self.sidebar && self.current().is_some() && !self.folded() {
            // A late restore must not fold the hunk the user just entered.
            self.reviews
                .fold(self.position.file, self.position.hunk, false);
        }
        Action::Stay
    }
}

pub const HELP: &str = "hunk  /  keys

j k         Move down or up.
d u         Move half a page.
g G         Go to the start or end.
h Tab       Focus the file tree.
h l Enter   Fold, expand, or open a file.
[ ]         Jump to the previous or next hunk in this file.
n N         Open the next or previous file, or move between search matches.
< > 0       Scroll left, right, or reset.
f /         Filter paths by substring or glob.
s           Search the filtered diff.
Esc         End the search. In the tree, also clear the filter.
v           Toggle review for the whole file without moving.
r           Toggle review for this hunk without folding it.
Space       Fold or expand this hunk.
V           Start or cancel a line selection.
c           Write or edit a comment.
x           Delete the current comment.
Shift+Enter Insert a newline in a comment. Ctrl+N also works.
Ctrl+U      Clear the current input.
Enter       Save the current input.
Esc Ctrl+C  Cancel the current input.
i           Show pull request details.
q           Print comments and quit.
Q y         Discard comments and quit.";
