use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Read},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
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
            fs::File::open(&path).with_context(|| path.display().to_string())?,
            sender,
        );
    }
    let cwd = env::current_dir()?;
    let root = cwd
        .ancestors()
        .find(|dir| dir.join(".jj").is_dir() || dir.join(".git").exists())
        .unwrap_or(&cwd);
    let revision = revision.as_deref().unwrap_or("@");
    ensure!(
        !revision.starts_with('-'),
        "Expected a revision, not an option"
    );
    if root.join(".jj").is_dir() {
        return run_diff(
            Command::new("jj").args([
                "diff",
                "--git",
                "--color",
                "never",
                "--no-pager",
                "-r",
                revision,
            ]),
            sender,
        );
    }

    git_diff(root, revision, sender)
}

fn git(root: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(root).arg("--no-optional-locks");
    command
}

fn git_diff(root: &Path, revision: &str, sender: &Sender<Message>) -> Result<()> {
    let diff = |base: &str| {
        run_diff(
            git(root).args([
                "diff",
                "--no-ext-diff",
                "--no-color",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                base,
                "--",
            ]),
            sender,
        )
    };
    if let Err(error) = diff(revision) {
        if !matches!(revision, "@" | "HEAD")
            || git(root)
                .args(["rev-parse", "--verify", "--quiet", "HEAD"])
                .output()?
                .status
                .code()
                != Some(1)
        {
            return Err(error);
        }
        // Before the first commit, compare tracked files to the empty tree.
        let empty = git(root)
            .args(["hash-object", "-t", "tree", "--stdin"])
            .output()?;
        ensure!(empty.status.success(), "Cannot resolve the empty Git tree");
        diff(std::str::from_utf8(&empty.stdout)?.trim())?;
    }

    if revision.contains("..") || revision.ends_with("^!") || revision.ends_with("^@") {
        return Ok(());
    }

    let paths = git(root)
        .args(["ls-files", "--others", "--exclude-standard", "-z"])
        .output()?;
    ensure!(
        paths.status.success(),
        "{}",
        String::from_utf8_lossy(&paths.stderr).trim()
    );
    for name in paths
        .stdout
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        let path = Path::new(OsStr::from_bytes(name));
        match untracked(root, path) {
            Ok(Some(message)) => sender.blocking_send(message)?,
            Ok(None) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| path.display().to_string()),
        }
    }
    Ok(())
}

fn untracked(root: &Path, path: &Path) -> io::Result<Option<Message>> {
    let file = root.join(path);
    let metadata = fs::symlink_metadata(&file)?;
    let (mode, content) = if metadata.is_symlink() {
        let target = fs::read_link(file)?.into_os_string().into_encoded_bytes();
        (0o120000, Some(target))
    } else if metadata.is_file() {
        let mode = if metadata.permissions().mode() & 0o100 != 0 {
            0o100755
        } else {
            0o100644
        };
        let mut reader = BufReader::new(fs::File::open(file)?);
        // Git treats a NUL in the first 8 KiB as a binary file.
        let content = if reader.fill_buf()?.contains(&0) {
            None
        } else {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            Some(bytes)
        };
        (mode, content)
    } else {
        return Ok(None);
    };
    Ok(Some(Message::Untracked {
        path: path.to_string_lossy().into_owned(),
        mode,
        content,
    }))
}

fn run_diff(command: &mut Command, sender: &Sender<Message>) -> Result<()> {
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
