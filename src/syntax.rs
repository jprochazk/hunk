use std::{collections::HashMap, ops::Range};

use hunk::{Patch, Row};
use ratatui::{
    style::{Color, Style, Stylize},
    text::Span,
};

use crate::app::Position;

const BRACKETS: [Color; 3] = [
    Color::Rgb(225, 190, 132),
    Color::Rgb(183, 166, 223),
    Color::Rgb(131, 197, 213),
];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct State {
    depth: usize,
    block: bool,
    quote: u8,
}

#[derive(Default, Clone, Copy)]
struct Sides {
    old: State,
    new: State,
}

impl Sides {
    fn advance(&mut self, text: &str, row: &Row, rust: bool) {
        let shared = row.old != 0 && row.new != 0 && self.old == self.new;
        if row.old != 0 {
            self.old.scan(text, rust, |_, _| {});
        }
        if shared {
            self.new = self.old;
        } else if row.new != 0 {
            self.new.scan(text, rust, |_, _| {});
        }
    }
}

#[derive(Default)]
pub struct Syntax {
    // Cache the state at each line boundary, not the rendered terminal cells.
    starts: HashMap<(usize, usize), Vec<Sides>>,
}

impl Syntax {
    pub fn state(&mut self, patch: &Patch, pos: Position) -> State {
        let file = &patch.files[pos.file];
        let rows = &file.hunks[pos.hunk].rows;
        let starts = self
            .starts
            .entry((pos.file, pos.hunk))
            .or_insert_with(|| vec![Sides::default()]);
        while starts.len() <= pos.line {
            let previous = &rows[starts.len() - 1];
            let mut sides = *starts.last().unwrap();
            sides.advance(&patch.text(previous), previous, file.path.ends_with(".rs"));
            starts.push(sides);
        }
        let sides = starts[pos.line];
        if rows[pos.line].new == 0 {
            sides.old
        } else {
            sides.new
        }
    }
}

impl State {
    fn scan(&mut self, text: &str, rust: bool, mut emit: impl FnMut(Range<usize>, Style)) {
        let bytes = text.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            let first = index;
            let rest = &bytes[index..];
            let byte = bytes[index];
            if self.block || (self.quote == 0 && rest.starts_with(b"/*")) {
                if !self.block {
                    index += 2;
                }
                if let Some(end) = memchr::memmem::find(&bytes[index..], b"*/") {
                    index += end + 2;
                    self.block = false;
                } else {
                    index = bytes.len();
                    self.block = true;
                }
                emit(first..index, Style::default().fg(super::ui::DIM).italic());
                continue;
            }
            if self.quote == 0 {
                if rest.starts_with(b"//") || rest.starts_with(b"# ") || rest.starts_with(b"-- ") {
                    emit(
                        index..bytes.len(),
                        Style::default().fg(super::ui::DIM).italic(),
                    );
                    break;
                }
                if matches!(byte, b'(' | b'[' | b'{' | b')' | b']' | b'}') {
                    let opening = matches!(byte, b'(' | b'[' | b'{');
                    if !opening {
                        self.depth = self.depth.saturating_sub(1);
                    }
                    emit(
                        index..index + 1,
                        Style::default().fg(BRACKETS[self.depth % BRACKETS.len()]),
                    );
                    if opening {
                        self.depth += 1;
                    }
                    index += 1;
                    continue;
                }
                if byte.is_ascii_alphabetic() || byte == b'_' {
                    index += 1;
                    while index < bytes.len()
                        && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
                    {
                        index += 1;
                    }
                    if matches!(
                        &text[first..index],
                        "let"
                            | "const"
                            | "fn"
                            | "pub"
                            | "mut"
                            | "return"
                            | "match"
                            | "for"
                            | "if"
                            | "else"
                            | "use"
                            | "async"
                            | "await"
                            | "function"
                            | "def"
                            | "class"
                            | "import"
                            | "from"
                            | "struct"
                            | "impl"
                            | "enum"
                            | "type"
                            | "export"
                            | "var"
                            | "func"
                            | "true"
                            | "false"
                    ) {
                        emit(first..index, Style::default().fg(super::ui::ACCENT).bold());
                    }
                    continue;
                }
                if !matches!(byte, b'"' | b'\'' | b'`') {
                    index += 1;
                    continue;
                }
                // Rust lifetimes start with an apostrophe but do not open a character literal.
                if rust
                    && byte == b'\''
                    && rest
                        .get(1)
                        .is_some_and(|next| next.is_ascii_alphabetic() || *next == b'_')
                    && rest.get(2) != Some(&b'\'')
                {
                    index += 1;
                    continue;
                }
                self.quote = byte;
                index += 1;
            }
            while index < bytes.len() {
                let current = bytes[index];
                index += 1;
                if current == self.quote {
                    self.quote = 0;
                    break;
                }
                if current == b'\\' && index < bytes.len() {
                    index += 1;
                }
            }
            emit(first..index, Style::default().fg(Color::LightYellow));
        }
    }

    pub fn highlight(mut self, text: &str, rust: bool) -> Vec<Span<'_>> {
        let mut spans = Vec::new();
        let mut start = 0;
        self.scan(text, rust, |range, style| {
            if start < range.start {
                spans.push(Span::raw(&text[start..range.start]));
            }
            start = range.end;
            spans.push(Span::styled(&text[range], style));
        });
        if start < text.len() {
            spans.push(Span::raw(&text[start..]));
        }
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brackets(state: &mut State, text: &str) -> Vec<Color> {
        let mut result = Vec::new();
        state.scan(text, true, |_, style| {
            if let Some(color) = style.fg
                && BRACKETS.contains(&color)
            {
                result.push(color);
            }
        });
        result
    }

    #[test]
    fn pairs_wrap_and_ignore_quotes_comments_and_lifetimes() {
        let mut state = State::default();
        let [outer, middle, inner] = BRACKETS;
        assert_eq!(
            brackets(&mut state, "fn test<'a>(input: &'a Vec<Item>) { // )"),
            [outer, outer, outer]
        );
        assert_eq!(
            brackets(&mut state, "let list = [call(\"[\\\"]\", b'}', /* ]"),
            [middle, inner]
        );
        assert_eq!(
            brackets(&mut state, " ) */ other())];"),
            [outer, outer, inner, middle]
        );
        assert_eq!(brackets(&mut state, "}"), [outer]);
    }

    #[test]
    fn depth_is_independent_on_each_side_and_resets_at_hunk_boundaries() {
        let mut patch = Patch::default();
        patch.feed(b"--- a/code.rs\n+++ b/code.rs\n@@ -1,3 +1,3 @@\n {\n-old((\n+new[\n line()\n@@ -50 +50 @@\n-hello\n+world\n");
        let mut cache = Syntax::default();
        let mut at = |hunk, line| {
            cache
                .state(
                    &patch,
                    Position {
                        file: 0,
                        hunk,
                        line,
                    },
                )
                .depth
        };
        assert_eq!(at(0, 3), 2);
        assert_eq!(at(0, 2), 1);
        assert_eq!(at(0, 1), 1);
        assert_eq!(at(1, 1), 0);
    }
}
