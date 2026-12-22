use std::{
    env,
    io::{self, Read},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
};

use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use clap::{Parser, Subcommand};
use tokio::sync::mpsc::Sender;

use crate::{Message, github};

#[derive(Parser)]
#[command(
    version,
    about,
    subcommand_negates_reqs = true,
    args_conflicts_with_subcommands = true
)]
pub struct Args {
    #[command(subcommand)]
    pub mode: Option<Mode>,
    /// Review this jj revision or compare the worktree to this Git revision.
    #[arg(short, long, conflicts_with = "patch")]
    revision: Option<String>,
    /// Read a unified diff from a file, or use - for stdin.
    #[arg(long)]
    patch: Option<PathBuf>,
}

impl Args {
    pub fn pr(mode: Mode) -> Self {
        Self {
            mode: Some(mode),
            revision: None,
            patch: None,
        }
    }
}

#[derive(Subcommand)]
pub enum Mode {
    /// Review a GitHub pull request or choose from your open requests.
    Pr {
        number: Option<u32>,
        /// Override the GitHub remote with OWNER/REPO.
        #[arg(short = 'R', long)]
        repo: Option<String>,
    },
}

pub fn start(args: Args, sender: Sender<Message>) {
    thread::spawn(move || {
        let local_diff = args.mode.is_none();
        let result = match args.mode {
            Some(Mode::Pr { number, repo }) => github::run(number, repo, &sender),
            None => local(args.revision, args.patch, &sender),
        };
        if local_diff || result.is_err() {
            let _ = sender.blocking_send(Message::Done(result));
        }
    });
}

fn stream(mut reader: impl Read, sender: &Sender<Message>) -> Result<()> {
    let mut buffer = [0; 65536];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        sender.blocking_send(Message::Data(Bytes::copy_from_slice(&buffer[..count])))?;
    }
}

fn local(revision: Option<String>, patch: Option<PathBuf>, sender: &Sender<Message>) -> Result<()> {
    if let Some(path) = patch {
        if path.as_os_str() == "-" {
            return stream(io::stdin().lock(), sender);
        }
        return stream(
            std::fs::File::open(&path).with_context(|| path.display().to_string())?,
            sender,
        );
    }
    let root = env::current_dir()?;
    let jj = root
        .ancestors()
        .find_map(|dir| {
            if dir.join(".jj").is_dir() {
                Some(true)
            } else if dir.join(".git").exists() {
                Some(false)
            } else {
                None
            }
        })
        .unwrap_or(false);
    let revision = revision.as_deref().unwrap_or("@");
    ensure!(
        !revision.starts_with('-'),
        "Expected a revision, not an option"
    );
    let mut command = if jj {
        Command::new("jj")
    } else {
        Command::new("git")
    };
    if jj {
        command.args([
            "diff",
            "--git",
            "--color",
            "never",
            "--no-pager",
            "-r",
            revision,
        ]);
    } else {
        command.args([
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            revision,
            "--",
        ]);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Cannot run {}", command.get_program().to_string_lossy()))?;
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let errors = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let result = stream(stdout, sender);
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();
    result?;
    if !status.success() {
        bail!("{}", String::from_utf8_lossy(&errors).trim());
    }
    Ok(())
}
