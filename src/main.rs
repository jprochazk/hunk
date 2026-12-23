mod app;
mod github;
mod history;
mod review;
mod source;
mod syntax;
mod tree;
mod ui;

#[cfg(test)]
mod tests;

use std::{
    fs::OpenOptions,
    io::{self, BufWriter, Write},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use bytes::Bytes;
use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind,
        KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use tokio::sync::mpsc;

use app::{Action, App};
use github::Pull;
use source::{Args, Mode};

#[derive(Debug)]
enum Message {
    Input(io::Result<Event>),
    Data(Bytes),
    History(history::History),
    Warning(String),
    Untracked {
        path: String,
        mode: u32,
        content: Option<Vec<u8>>,
    },
    Pulls(Vec<Pull>),
    Info(Result<String>),
    Done(Result<()>),
}

struct Screen;

impl Drop for Screen {
    fn drop(&mut self) {
        if let Ok(mut tty) = OpenOptions::new().write(true).open("/dev/tty") {
            let _ = execute!(
                tty,
                Show,
                PopKeyboardEnhancementFlags,
                DisableBracketedPaste,
                LeaveAlternateScreen
            );
        }
        let _ = terminal::disable_raw_mode();
    }
}

fn input(sender: mpsc::Sender<Message>) {
    thread::spawn(move || {
        loop {
            let event = event::read();
            if matches!(&event,Ok(Event::Key(key)) if key.kind==KeyEventKind::Release) {
                continue;
            }
            let failed = event.is_err();
            if sender.blocking_send(Message::Input(event)).is_err() || failed {
                break;
            }
        }
    });
}

fn run(args: Args, app: &mut App) -> Result<()> {
    let (sender, mut receiver) = mpsc::channel(64);
    app.loading = true;
    let fresh = args.fresh;
    app.pr = args.mode.is_some();
    if matches!(args.mode, Some(Mode::Pr { number: None, .. })) {
        app.pulls = Some(vec![]);
    }
    source::start(args, sender.clone());
    let mut tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
    terminal::enable_raw_mode()?;
    let _screen = Screen;
    execute!(
        tty,
        EnterAlternateScreen,
        EnableBracketedPaste,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )?;
    let mut terminal = Terminal::new(CrosstermBackend::new(BufWriter::new(tty)))?;
    input(sender.clone());

    let mut next = receiver.try_recv().ok();
    loop {
        let start = Instant::now();
        while let Some(message) = next.take() {
            match message {
                Message::Input(event) => match app.handle(event?) {
                    Action::Stay => {}
                    Action::Quit => {
                        app.reviews.sync(&app.patch, true);
                        return Ok(());
                    }
                    Action::Open(pull) => {
                        *app = App::default();
                        app.pr = true;
                        app.loading = true;
                        let mode = Mode::Pr {
                            number: Some(pull.number),
                            repo: Some(pull.repo),
                        };
                        source::start(Args::pr(mode, fresh), sender.clone());
                    }
                },
                Message::History(history) => app.reviews.history = Some(history),
                Message::Warning(warning) => app.status = warning,
                Message::Data(data) => app.feed(&data),
                Message::Untracked {
                    path,
                    mode,
                    content,
                } => {
                    app.patch.add_untracked(&path, mode, content.as_deref());
                    app.reviews.sync(&app.patch, true);
                    app.tree.dirty = true;
                }
                Message::Pulls(pulls) => {
                    app.pulls = Some(pulls);
                    app.loading = false;
                }
                Message::Info(info) => {
                    app.info = Some(
                        info.unwrap_or_else(|error| format!("Cannot load PR details: {error:#}")),
                    );
                    if matches!(app.overlay, Some(app::Overlay::Info)) {
                        app.scroll = 0;
                    }
                }
                Message::Done(result) => {
                    app.patch.finish();
                    app.reviews.sync(&app.patch, true);
                    app.loading = false;
                    app.tree.dirty = true;
                    if let Err(error) = result {
                        app.failure = Some(format!("{error:#}"));
                    }
                }
            }
            if start.elapsed() >= Duration::from_millis(3) {
                break;
            }
            next = receiver.try_recv().ok();
        }
        terminal.draw(|frame| ui::draw(frame, app))?;
        next = receiver.blocking_recv();
    }
}

fn main() -> Result<()> {
    let mut app = App::default();
    let result = run(Args::cli(), &mut app);
    io::stdout().write_all(app.markdown().as_bytes())?;
    result
}
