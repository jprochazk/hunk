use crossterm::event::{Event, KeyCode::*, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use crate::{
    app::{Action, App, Position},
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
            '\x1b' => KeyEvent::from(Esc),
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
fn review_toggles_the_whole_file_without_moving() {
    let mut app = reviewer();
    press(&mut app, "jv");
    assert!(app.file_reviewed(0));
    assert_eq!(app.position.line, 1);
    press(&mut app, "]");
    assert!(screen(&mut app, 100, 12)[0].contains("✓ src/file.rs"));
    let position = app.position;
    press(&mut app, "hv");
    assert!(!app.file_reviewed(0));
    assert!(app.sidebar);
    press(&mut app, "jv");
    assert!(app.file_reviewed(1));
    assert!(app.sidebar);
    assert_eq!(app.position, position);
    assert_eq!(app.tree.entries[app.tree.cursor].file, Some(1));
    press(&mut app, "klv");
    assert!(app.file_reviewed(0));
    assert_eq!(app.position, position);
}

#[test]
fn file_review_handles_streaming_and_files_without_hunks() {
    let mut app = App::default();
    app.feed(b"diff --git a/file b/file\n");
    press(&mut app, "v");
    assert!(app.file_reviewed(0));
    app.feed(b"--- a/file\n+++ b/file\n@@ -1 +1 @@\n-one\n+two\n@@ -6 +6 @@\n-three\n+four\n");
    press(&mut app, "]");
    assert_eq!(app.position.hunk, 1);
    assert!(app.file_reviewed(0));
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
    assert!(small[2].contains("world"));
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
    assert_eq!(app.position.line, 0);
    assert!(screen(&mut app, 90, 12)[2].contains("hello"));
}

#[test]
fn file_filter_scopes_navigation_and_search() {
    let mut app = reviewer();
    press(&mut app, "f*.rs\n\tn");
    assert_eq!(app.position.file, 0);
    press(&mut app, "snew\nn");
    assert_eq!(app.position.file, 0);
    assert_eq!(app.position.line, 2);
    press(&mut app, "f\u{15}.md\nl");
    assert_eq!(app.position.file, 1);
    assert_eq!(app.view.top, app.position);
}

#[test]
fn tree_escape_clears_the_filter_without_changing_focus() {
    let mut app = reviewer();
    press(&mut app, "f.md\n");
    assert!(app.sidebar);
    assert_eq!(app.tree.entries.len(), 1);
    press(&mut app, "\x1b");
    assert!(app.tree.filter.is_empty());
    assert!(app.sidebar);
    screen(&mut app, 100, 12);
    assert_eq!(app.tree.entries.len(), 3);
    assert_eq!(app.tree.entries[app.tree.cursor].file, Some(1));
    let cursor = app.tree.cursor;
    press(&mut app, "\x1b");
    assert!(app.sidebar);
    assert_eq!(app.tree.cursor, cursor);
    assert_eq!(app.position, Position::default());
}

#[test]
fn file_navigation_returns_to_the_diff_and_search_takes_precedence() {
    let mut app = reviewer();
    press(&mut app, "]jhn");
    assert!(!app.sidebar);
    assert_eq!(
        app.position,
        Position {
            file: 1,
            ..Position::default()
        }
    );
    assert_eq!(app.view.top, app.position);
    press(&mut app, "N");
    assert_eq!(app.position, Position::default());
    assert!(!app.sidebar);
    press(&mut app, "snew\nn");
    assert_eq!(app.position.file, 1);
    press(&mut app, "N");
    assert_eq!(app.position.file, 0);
    assert_eq!(app.position.line, 2);
    press(&mut app, "\x1bnN");
    assert!(app.search.is_empty());
    assert_eq!(app.position, Position::default());
    assert!(!app.sidebar);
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
fn the_diff_shows_only_the_current_file_and_hunk_jumps_stay_in_it() {
    let mut app = reviewer();
    let first = screen(&mut app, 95, 14);
    assert!(first[1].contains("@@ -8,2"));
    assert!(first[5].contains("current"));
    assert!(first[6].contains("@@ -22"));
    assert!(first[8].contains("world"));
    assert!(!first.join("").contains("new docs"));

    press(&mut app, "]]");
    let second = screen(&mut app, 95, 14);
    assert!(second[1].contains("@@ -22"));
    assert_eq!(app.position.file, 0);
    assert_eq!(app.position.hunk, 1);
    assert_eq!(app.position.line, 0);
    press(&mut app, "[[");
    assert_eq!(app.position, Position::default());
    press(&mut app, "n");
    let other = screen(&mut app, 95, 14);
    assert!(other[2].contains("new docs"));
    assert!(!other.join("").contains("obsolete"));
}

#[test]
fn movement_crosses_hunks_but_not_files() {
    let mut app = reviewer();
    screen(&mut app, 100, 11);
    press(&mut app, "d");
    assert_eq!((app.position.hunk, app.position.line), (1, 0));
    press(&mut app, "u");
    assert_eq!(app.position, Position::default());
    press(&mut app, "jjjVj");
    assert_eq!((app.position.hunk, app.position.line), (1, 0));
    assert!(app.anchor.is_none());
    assert!(screen(&mut app, 100, 6)[4].contains("hello"));
    press(&mut app, "k");
    assert_eq!((app.position.hunk, app.position.line), (0, 3));
    press(&mut app, "Gj");
    assert_eq!(
        app.position,
        Position {
            file: 0,
            hunk: 1,
            line: 1
        }
    );
    press(&mut app, "gk");
    assert_eq!(app.position, Position::default());
}

#[test]
fn inline_comments_and_drafts_are_scoped_to_their_hunks() {
    let mut app = reviewer();
    press(&mut app, "cfirst note\njjjjcsecond note");
    let rows = screen(&mut app, 100, 14);
    assert!(rows[3].contains("first note"));
    assert!(rows[9].contains("second note"));
    assert_eq!(rows.join("").matches("second note").count(), 1);
    press(&mut app, "\n");
    assert_eq!(
        app.markdown(),
        "## src/file.rs:8 (-)\nfirst note\n\n## src/file.rs:22 (-)\nsecond note\n"
    );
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
