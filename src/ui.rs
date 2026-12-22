use std::borrow::Cow;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, Editor, Position, Prompt};

const ACCENT: Color = Color::Rgb(115, 210, 218);
const DIM: Color = Color::Rgb(143, 156, 176);
const BAR: Color = Color::Rgb(41, 49, 65);
const SELECT: Color = Color::Rgb(52, 69, 89);
const GREEN: Color = Color::Rgb(140, 226, 164);
const RED: Color = Color::Rgb(255, 150, 152);

fn clean(text: &str) -> Cow<'_, str> {
    if !text.chars().any(char::is_control) {
        return Cow::Borrowed(text);
    }
    let mut result = String::new();
    for ch in text.chars() {
        match ch {
            '\t' => result.push_str("    "),
            ch if ch.is_control() => result.push('�'),
            _ => result.push(ch),
        }
    }
    Cow::Owned(result)
}

fn row(area: Rect, index: u16) -> Rect {
    Rect::new(area.x, area.y + index, area.width, 1)
}

fn keep_visible(top: &mut usize, cursor: usize, height: usize) {
    *top = (*top)
        .min(cursor)
        .max((cursor + 1).saturating_sub(height.max(1)));
}

fn render_tree(frame: &mut Frame, area: Rect, app: &mut App) {
    keep_visible(
        &mut app.tree.top,
        app.tree.cursor,
        area.height.saturating_sub(1) as usize,
    );
    let tree = &app.tree;
    let title = if tree.filter.is_empty() {
        format!(" Files   {}", app.patch.files.len())
    } else {
        format!(" / {}", clean(&tree.filter))
    };
    frame.render_widget(
        Paragraph::new(title)
            .bg(BAR)
            .fg(if app.sidebar { ACCENT } else { DIM }),
        row(area, 0),
    );
    let height = area.height.saturating_sub(1) as usize;
    for (offset, entry) in tree.entries.iter().skip(tree.top).take(height).enumerate() {
        let active = entry.file == Some(app.position.file);
        let selected = tree.cursor == tree.top + offset && app.sidebar;
        let (icon, color) = if let Some(file) = entry.file {
            if app.file_reviewed(file) {
                ("✓ ", GREEN)
            } else if active {
                ("  ", ACCENT)
            } else {
                ("  ", Color::Reset)
            }
        } else if tree.closed(entry) {
            ("▸ ", DIM)
        } else {
            ("▾ ", DIM)
        };
        let name = entry
            .path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        let indent = (2 * entry.depth).min(area.width.saturating_sub(9) as usize);
        let space = (area.width as usize).saturating_sub(indent + 4);
        let mut tail = name;
        if name.width() > space {
            let mut used = 1;
            tail = "";
            for (index, ch) in name.char_indices().rev() {
                used += ch.width().unwrap_or(1);
                if used > space {
                    break;
                }
                tail = &name[index..];
            }
        }
        let ellipsis = if name == tail { "" } else { "…" };
        let focus = if active { "›" } else { " " };
        let label = format!("{focus}{}{icon}{ellipsis}{tail}", " ".repeat(indent));
        let line = Paragraph::new(label).fg(color);
        frame.render_widget(
            if selected {
                line.bg(SELECT).bold()
            } else {
                line
            },
            row(area, offset as u16 + 1),
        );
    }
}

fn visible(text: &str, left: usize, width: usize) -> Cow<'_, str> {
    if text.is_ascii() && !text.as_bytes().iter().any(u8::is_ascii_control) {
        return Cow::Borrowed(
            &text[left.min(text.len())..text.len().min(left.saturating_add(width))],
        );
    }
    let mut output = String::new();
    let mut column = 0;
    for ch in text.chars() {
        if column >= left.saturating_add(width) {
            break;
        }
        let count = if ch == '\t' {
            4
        } else {
            ch.width().unwrap_or(1)
        };
        if column >= left {
            if ch == '\t' {
                output.push_str("    ");
            } else {
                output.push(if ch.is_control() { '�' } else { ch });
            }
        }
        column += count;
    }
    Cow::Owned(output)
}

fn highlight<'text>(text: &'text str, search: &str) -> Vec<Span<'text>> {
    if !search.is_empty() && text.contains(search) {
        let mut spans = Vec::new();
        let mut start = 0;
        for (index, hit) in text.match_indices(search) {
            spans.push(Span::raw(&text[start..index]));
            spans.push(hit.black().on_yellow());
            start = index + hit.len();
        }
        spans.push(Span::raw(&text[start..]));
        return spans;
    }
    if ["//", "# ", "-- "]
        .iter()
        .any(|prefix| text.trim_start().starts_with(prefix))
    {
        return vec![text.italic().fg(DIM)];
    }
    let mut spans = Vec::new();
    let mut start = 0;
    let mut index = 0;
    let bytes = text.as_bytes();
    while index < bytes.len() {
        let first = index;
        match bytes[index] {
            b'"' | b'\'' | b'`' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() && bytes[index] != quote {
                    if bytes[index] == b'\\' {
                        index += 1;
                    }
                    index += 1;
                }
                if index >= bytes.len() {
                    break;
                }
                index += 1;
                spans.push(Span::raw(&text[start..first]));
                spans.push(text[first..index].fg(Color::LightYellow));
                start = index;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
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
                    spans.push(Span::raw(&text[start..first]));
                    spans.push(text[first..index].bold().fg(ACCENT));
                    start = index;
                }
            }
            _ => index += 1,
        }
    }
    spans.push(Span::raw(&text[start..]));
    spans
}

const NOTE_LABEL: &str = "  │ comment    ";
const NOTE_CONT: &str = "  │            ";

struct Inline {
    rows: Vec<String>,
    cursor: Option<(usize, usize)>,
}

impl Inline {
    fn layout(text: &str, cursor: Option<usize>, width: u16) -> Self {
        let width = width as usize - NOTE_LABEL.width();
        let mut rows = Vec::new();
        let mut line = String::new();
        let mut column = 0;
        let mut caret = None;
        for (index, grapheme) in text.grapheme_indices(true) {
            let symbol = clean(grapheme);
            let cells = symbol.width();
            if grapheme != "\n" && column + cells > width {
                rows.push(std::mem::take(&mut line));
                column = 0;
            }
            if cursor == Some(index) {
                caret = Some((rows.len(), column));
            }
            if grapheme == "\n" {
                rows.push(std::mem::take(&mut line));
                column = 0;
            } else {
                line.push_str(&symbol);
                column += cells;
            }
        }
        if cursor == Some(text.len()) {
            caret = Some((rows.len(), column));
        }
        rows.push(line);
        if let Some((line, column)) = &mut caret
            && *column == width
        {
            *column = 0;
            *line += 1;
            if *line == rows.len() {
                rows.push(String::new());
            }
        }
        Self {
            rows,
            cursor: caret,
        }
    }

    fn draw(&self, frame: &mut Frame, area: Rect) {
        let height = area.height as usize;
        let mut top = 0;
        let color = if let Some((line, column)) = self.cursor {
            keep_visible(&mut top, line, height);
            frame.set_cursor_position((
                area.x + (NOTE_LABEL.width() + column) as u16,
                area.y + (line - top) as u16,
            ));
            ACCENT
        } else {
            Color::Yellow
        };
        for (offset, text) in self.rows.iter().skip(top).take(height).enumerate() {
            let label = if offset == 0 { NOTE_LABEL } else { NOTE_CONT };
            let line = Line::from(vec![label.bold().fg(color), Span::raw(text.as_str())]);
            frame.render_widget(Paragraph::new(line).bg(BAR), row(area, offset as u16));
        }
    }
}

fn inline(app: &App, index: usize, width: u16) -> Option<Inline> {
    if let Some(editor) = &app.editor
        && let Prompt::Comment(_, last) = editor.kind
        && last == index
    {
        return Some(Inline::layout(&editor.text, Some(editor.cursor), width));
    }
    let (_, note) = app.comment(Position {
        line: index,
        ..app.position
    })?;
    (note.last == index).then(|| Inline::layout(&note.text, None, width))
}

fn diff_top(app: &App, width: u16) -> usize {
    let focus = match app.editor.as_ref().map(|editor| &editor.kind) {
        Some(Prompt::Comment(_, last)) => *last,
        _ => app.position.line,
    };
    let top = app.view.top.min(focus);
    let mut remaining = app.view.height;
    for index in (top..=focus).rev() {
        let height = 1 + inline(app, index, width).map_or(0, |note| note.rows.len());
        if height > remaining {
            return (index + 1).min(focus);
        }
        remaining -= height;
    }
    top
}

fn render_diff(frame: &mut Frame, area: Rect, app: &mut App) {
    let pos = app.position;
    let Some(file) = app.patch.files.get(pos.file) else {
        let message = if app.loading {
            " Loading diff…"
        } else {
            " No changes."
        };
        frame.render_widget(Paragraph::new(message).fg(DIM), area);
        return;
    };
    let viewed = if app.hunk_reviewed() { "✓ " } else { "" };
    let label = if file.hunks.is_empty() {
        format!(" {viewed}{}", file.path)
    } else {
        format!(
            " {viewed}{}/{}  {}",
            pos.hunk + 1,
            file.hunks.len(),
            file.path
        )
    };
    frame.render_widget(
        Paragraph::new(label).bold().bg(BAR).fg(ACCENT),
        row(area, 0),
    );
    app.view.top = diff_top(app, area.width);
    let Some(hunk) = app.current() else {
        for (index, detail) in file
            .details
            .iter()
            .take(area.height as usize - 1)
            .enumerate()
        {
            frame.render_widget(
                Paragraph::new(format!(" {}", clean(detail))),
                row(area, index as u16 + 1),
            );
        }
        return;
    };
    frame.render_widget(
        Paragraph::new(format!(" {}", clean(&hunk.header))).fg(DIM),
        row(area, 1),
    );
    let mut offset = 2;
    for (index, change) in hunk.rows.iter().enumerate().skip(app.view.top) {
        if offset >= area.height {
            break;
        }
        let cursor = index == pos.line;
        let selected = app
            .anchor
            .is_some_and(|start| (start.min(pos.line)..=start.max(pos.line)).contains(&index));
        let note = app.comment(Position { line: index, ..pos }).is_some();
        let marker = if note {
            "●"
        } else if cursor {
            "›"
        } else {
            " "
        };
        let (sign, color, background) = if change.old == 0 {
            ("+", GREEN, Color::Rgb(24, 49, 39))
        } else if change.new == 0 {
            ("-", RED, Color::Rgb(56, 32, 41))
        } else {
            (" ", Color::Reset, Color::Reset)
        };
        let number = |value: u32| {
            if value == 0 {
                String::new()
            } else {
                value.to_string()
            }
        };
        let gutter = format!(
            "{marker}{:>5} {:>5} {sign} ",
            number(change.old),
            number(change.new)
        );
        let text = app.patch.text(change);
        let clipped = visible(
            &text,
            app.view.left,
            (area.width as usize).saturating_sub(gutter.width()),
        );
        let mut spans = vec![gutter.fg(if note {
            Color::Yellow
        } else if cursor {
            ACCENT
        } else {
            DIM
        })];
        spans.extend(highlight(&clipped, &app.search));
        let mut style = Style::default().fg(color).bg(if cursor || selected {
            SELECT
        } else {
            background
        });
        if cursor && !app.sidebar {
            style = style.add_modifier(Modifier::BOLD);
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(style),
            row(area, offset),
        );
        offset += 1;
        if offset < area.height
            && let Some(note) = inline(app, index, area.width)
        {
            let height = note.rows.len().min((area.height - offset) as usize) as u16;
            note.draw(
                frame,
                Rect {
                    y: area.y + offset,
                    height,
                    ..area
                },
            );
            offset += height;
        }
    }
}

fn render_prompt(frame: &mut Frame, area: Rect, editor: &Editor) {
    let label = match editor.kind {
        Prompt::Search => " search ",
        Prompt::Filter(_) => " filter ",
        Prompt::Comment(..) => return,
    };
    let column = clean(&editor.text[..editor.cursor]).width();
    let width = area.width as usize - label.len();
    let left = column.saturating_sub(width - 1);
    let text = visible(&editor.text, left, width);
    let line = Line::from(vec![label.fg(ACCENT), Span::raw(text)]);
    frame.render_widget(Paragraph::new(line).bg(BAR), area);
    frame.set_cursor_position((area.x + (label.len() + column - left) as u16, area.y));
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    if area.height < 6 || area.width < 24 {
        frame.render_widget(Paragraph::new("Resize the terminal"), area);
        return;
    }
    app.tree.sync(&app.patch.files, app.position.file);
    let footer = row(area, area.height - 1);
    let mut content = Rect {
        height: area.height - 1,
        ..area
    };
    if let Some(overlay) = &app.overlay {
        let overlay = match overlay {
            crate::app::Overlay::Help => crate::app::HELP,
            crate::app::Overlay::Info => app
                .info
                .as_deref()
                .or(app.failure.as_deref())
                .unwrap_or("Loading PR details…"),
        };
        let text = overlay
            .split('\n')
            .map(|line| clean(line))
            .collect::<Vec<_>>()
            .join("\n");
        let body = Paragraph::new(text).wrap(Wrap { trim: false });
        app.scroll = app.scroll.min(
            body.line_count(area.width)
                .saturating_sub(content.height as usize),
        );
        frame.render_widget(body.scroll((app.scroll as u16, 0)), content);
        frame.render_widget(
            Paragraph::new(" j/k scroll    Esc close")
                .bg(BAR)
                .fg(ACCENT),
            footer,
        );
        return;
    }
    if let Some(list) = &app.pulls {
        let title = if app.loading {
            " Loading pull requests…"
        } else if list.is_empty() {
            " No open pull requests."
        } else {
            " Pull requests   /   requested reviews and your PRs"
        };
        frame.render_widget(Paragraph::new(title).bg(BAR).fg(ACCENT), row(content, 0));
        app.view.height = content.height as usize - 1;
        keep_visible(&mut app.view.top, app.selected, app.view.height);
        for (index, pull) in list
            .iter()
            .skip(app.view.top)
            .take(app.view.height)
            .enumerate()
        {
            let item = format!(
                " {} #{}   {}   @{}",
                pull.repo,
                pull.number,
                clean(&pull.title),
                clean(&pull.author)
            );
            let line = Paragraph::new(item);
            frame.render_widget(
                if app.selected == app.view.top + index {
                    line.bg(SELECT)
                } else {
                    line
                },
                row(content, index as u16 + 1),
            );
        }
    } else {
        if let Some(editor) = &app.editor
            && !matches!(editor.kind, Prompt::Comment(..))
        {
            content.height -= 1;
            render_prompt(frame, row(area, content.height), editor);
        }
        let sidebar = if area.width >= 72 {
            (area.width / 4).clamp(22, 46)
        } else if app.sidebar {
            area.width
        } else {
            0
        };
        if sidebar > 0 {
            render_tree(
                frame,
                Rect {
                    width: sidebar,
                    ..content
                },
                app,
            );
        }
        app.view.height = content.height.saturating_sub(2) as usize;
        if sidebar < area.width {
            render_diff(
                frame,
                Rect {
                    x: area.x + sidebar,
                    width: area.width - sidebar,
                    ..content
                },
                app,
            );
        }
    }
    let status = if app.discard {
        " Discard all comments?  y confirm   any other key cancel".into()
    } else if let Some(editor) = &app.editor {
        match editor.kind {
            Prompt::Comment(..) => " Enter save   Shift+Enter newline   Esc/Ctrl+C cancel".into(),
            Prompt::Filter(_) => " Enter apply   Esc/Ctrl+C cancel   e.g. *.rs or src/".into(),
            Prompt::Search => " Enter search   Esc/Ctrl+C cancel".into(),
        }
    } else if !app.status.is_empty() {
        format!(" {}", clean(&app.status))
    } else if let Some(error) = &app.failure {
        format!(" Error: {}", clean(error))
    } else if app.pulls.is_some() {
        " j/k select    Enter open    q quit".into()
    } else {
        let info = if app.pr { " i PR " } else { "" };
        let loading = if app.loading { " loading…" } else { "" };
        format!(
            " {} notes  {info} [ ] hunks   f files   s search   c comment   ? help   q output{loading}",
            app.comments.len()
        )
    };
    frame.render_widget(
        Paragraph::new(status)
            .bg(BAR)
            .fg(if app.failure.is_some() || app.discard {
                RED
            } else {
                DIM
            }),
        footer,
    );
}
