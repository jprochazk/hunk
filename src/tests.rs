use crossterm::event::{Event, KeyCode::*, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use crate::{
    app::{Action, App},
    ui,
};

fn reviewer() -> App {
    let mut app = App::default();
    app.feed(b"--- a/src/file.rs\n+++ b/src/file.rs\n@@ -8,2 +8,2 @@\n-old\n-obsolete\n+new\n+current\n@@ -22 +22 @@\n-hello\n+world\n--- a/docs.md\n+++ b/docs.md\n@@ -0,0 +1 @@\n+new docs\n");
    app
}

fn press(app: &mut App, keys: &str) -> Action {
    let mut action = Action::Stay;
    for ch in keys.chars() {
        let event = match ch {
            '\n' => KeyEvent::from(Enter),
            '\t' => KeyEvent::from(Tab),
            '\u{3}' => KeyEvent::new(Char('c'), KeyModifiers::CONTROL),
            '\u{e}' => KeyEvent::new(Char('n'), KeyModifiers::CONTROL),
            '\u{15}' => KeyEvent::new(Char('u'), KeyModifiers::CONTROL),
            _ => KeyEvent::from(Char(ch)),
        };
        action = app.handle(Event::Key(event));
    }
    action
}

#[test]
fn cancel_does_not_change_saved_comments() {
    let mut app = reviewer();
    press(&mut app, "Vjcfirst\nclost\u{3}\u{3}sxyz\u{3}f*.md\u{3}");
    assert!(app.search.is_empty());
    assert!(app.tree.filter.is_empty());
    assert_eq!(app.markdown(), "## src/file.rs:8-9 (-)\nfirst\n");
    press(&mut app, "\tc🦀\u{e}body\njcanother\n");
    assert_eq!(
        app.markdown(),
        "## src/file.rs:8-9 (-)\nfirst🦀\nbody\n\n## src/file.rs:8 (+)\nanother\n"
    );
    press(&mut app, "xQn");
    assert_eq!(app.comments.len(), 1);
    assert!(matches!(press(&mut app, "Qy"), Action::Quit));
    assert!(app.markdown().is_empty());
}

#[test]
fn file_review_is_independent_of_focus_and_hunk_review() {
    let mut app = reviewer();
    press(&mut app, "jvh");
    assert!(app.hunk_reviewed());
    assert!(!app.file_reviewed(0));
    let cursor = app.tree.cursor;
    let position = app.position;
    press(&mut app, "v");
    assert!(app.file_reviewed(0));
    assert!(app.sidebar);
    assert_eq!(app.tree.cursor, cursor);
    press(&mut app, "jv");
    assert!(app.file_reviewed(1));
    assert!(app.sidebar);
    assert_eq!(app.position, position);
    press(&mut app, "kl]");
    assert!(app.hunk_reviewed());
    press(&mut app, "v");
    assert!(!app.hunk_reviewed());
    assert!(!app.file_reviewed(0));
    press(&mut app, "[");
    assert!(app.hunk_reviewed());
    press(&mut app, "hvv");
    assert!(!app.file_reviewed(0));
    assert!(!app.hunk_reviewed());
    assert!(app.file_reviewed(1));
}

#[test]
fn file_review_handles_streaming_and_files_without_hunks() {
    let mut app = App::default();
    app.feed(b"diff --git a/file b/file\n");
    press(&mut app, "hv");
    assert!(app.file_reviewed(0));
    app.feed(b"--- a/file\n+++ b/file\n@@ -1 +1 @@\n-one\n+two\n@@ -6 +6 @@\n-three\n+four\n");
    press(&mut app, "l]");
    assert!(app.hunk_reviewed());
    press(&mut app, "hv");
    assert!(!app.file_reviewed(0));
}

#[test]
fn navigation_does_not_scroll_or_open_an_editor() {
    let mut app = reviewer();
    press(&mut app, "hlle");
    assert_eq!(app.view.left, 0);
    assert!(app.editor.is_none());
    press(&mut app, ">");
    assert_eq!(app.view.left, 8);
    press(&mut app, "<");
    assert_eq!(app.view.left, 0);
}

fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| ui::draw(frame, app)).unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .chunks(width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect()
}

#[test]
fn inline_comments_replace_the_draft_and_stay_visible_after_moving() {
    let mut app = reviewer();
    press(&mut app, "Vjcnote");
    app.handle(Event::Key(KeyEvent::new(Enter, KeyModifiers::SHIFT)));
    press(&mut app, "detail");
    let draft = screen(&mut app, 100, 14);
    assert!(draft[3].contains("obsolete"));
    assert!(draft[4].contains("note"));
    assert!(draft[5].contains("detail"));
    assert!(draft[6].contains("new"));
    press(&mut app, "\njcsecond\nj");
    let saved = screen(&mut app, 100, 14);
    assert!(saved[4].contains("note"));
    assert!(saved[5].contains("detail"));
    assert!(saved[7].contains("second"));
    assert!(saved[8].contains("current"));
    press(&mut app, "gc\u{15}changed");
    let editing = screen(&mut app, 100, 14);
    assert!(editing[4].contains("changed"));
    assert!(editing[5].contains("new"));
    assert!(!editing.join("").contains("detail"));
    press(&mut app, "\u{3}");
    assert_eq!(
        app.markdown(),
        "## src/file.rs:8-9 (-)\nnote\ndetail\n\n## src/file.rs:8 (+)\nsecond\n"
    );
}

#[test]
fn inline_editor_scrolls_at_the_bottom_and_wraps_after_resize() {
    let mut app = reviewer();
    press(&mut app, "Gc123456789abcdefgh");
    let small = screen(&mut app, 24, 6);
    assert!(small[2].contains("current"));
    assert!(small[3].contains("123456789"));
    assert!(small[4].contains("abcdefgh"));
    app.handle(Event::Key(KeyEvent::new(Enter, KeyModifiers::SHIFT)));
    press(&mut app, "end");
    let small = screen(&mut app, 24, 6);
    assert!(small[4].contains("end"));
    let wide = screen(&mut app, 90, 12);
    assert!(wide[3].contains("123456789abcdefgh"));
    assert!(wide[4].contains("end"));
    press(&mut app, "\nk");
    assert_eq!(app.position.line, 2);
    assert!(screen(&mut app, 90, 12)[2].contains("new"));
}

#[test]
fn file_filter_scopes_navigation_and_search() {
    let mut app = reviewer();
    press(&mut app, "f*.rs\n\tGv");
    assert_eq!(app.position.line, 3);
    press(&mut app, "]");
    assert_eq!(app.view.top, 0);
    assert_eq!(app.position.line, 0);
    assert_eq!(app.position.hunk, 1);
    press(&mut app, "]snew\n");
    assert_eq!(app.position.file, 0);
    assert_eq!(app.position.line, 2);
    press(&mut app, "f\u{15}.md\nl");
    assert_eq!(app.position.file, 1);
    assert_eq!(app.position.line, 0);
    assert_eq!(app.view.top, 0);
}

#[test]
fn streaming_never_changes_the_active_hunk() {
    let mut app = reviewer();
    press(&mut app, "]jcmarker\nh");
    let before = app.position;
    app.feed(b"--- a/aaa/other\n+++ b/aaa/other\n@@ -1 +1 @@\n-old\n+new\n");
    app.tree.sync(&app.patch.files, app.position.file);
    assert_eq!(app.position, before);
    assert_eq!(app.tree.entries[app.tree.cursor].path, "src/file.rs");
    assert_eq!(app.markdown(), "## src/file.rs:22 (+)\nmarker\n");
}

#[test]
fn only_the_focused_hunk_is_visible() {
    let mut app = reviewer();
    let mut terminal = Terminal::new(TestBackend::new(95, 14)).unwrap();
    let render = |app: &mut App, terminal: &mut Terminal<TestBackend>| {
        terminal.draw(|frame| ui::draw(frame, app)).unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    let first = render(&mut app, &mut terminal);
    assert!(first.contains("obsolete"));
    assert!(!first.contains("world"));
    press(&mut app, "]");
    let second = render(&mut app, &mut terminal);
    assert!(second.contains("world"));
    assert!(!second.contains("obsolete"));
}

#[test]
fn empty_and_small_terminals_allow_cancel() {
    let mut app = App::default();
    press(&mut app, "vVjlc[]h[]f*.rs");
    for (width, height) in [(12, 3), (24, 6), (72, 9)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| ui::draw(frame, &mut app)).unwrap();
    }
    assert!(matches!(press(&mut app, "\u{3}q"), Action::Quit));
}
