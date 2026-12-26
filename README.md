# hunk

Review a Git, jj, or GitHub diff one file at a time. The UI uses `/dev/tty`.
When you quit with `q`, hunk prints your comments to stdout. It does not edit
source files or post comments to GitHub.

## Install

### Cargo Binstall

Use [Cargo Binstall](https://github.com/cargo-bins/cargo-binstall) to install
the prebuilt binary for x86-64 Linux or Apple silicon:

```sh
cargo binstall --git https://github.com/jprochazk/hunk --strategies crate-meta-data hunk
```

Binstall reads the manifest from GitHub, not crates.io. The command fails
rather than compiling from source if the release is unavailable.

### Manual download

Download the archive for your platform from the
[latest release](https://github.com/jprochazk/hunk/releases/latest):

| Platform | Archive |
| --- | --- |
| x86-64 Linux (glibc) | [hunk-x86_64-unknown-linux-gnu.tar.gz](https://github.com/jprochazk/hunk/releases/latest/download/hunk-x86_64-unknown-linux-gnu.tar.gz) |
| macOS (Apple silicon) | [hunk-aarch64-apple-darwin.tar.gz](https://github.com/jprochazk/hunk/releases/latest/download/hunk-aarch64-apple-darwin.tar.gz) |

Extract `hunk` into a directory on your `PATH`. On Linux, the binary needs
the D-Bus runtime library. To verify the download and install it with the
GitHub CLI, set `archive` to the filename for your platform:

```sh
archive=hunk-x86_64-unknown-linux-gnu.tar.gz
gh release verify-asset "$archive" -R jprochazk/hunk
gh attestation verify "$archive" -R jprochazk/hunk \
  --signer-workflow jprochazk/hunk/.github/workflows/release.yml
mkdir -p "$HOME/.local/bin"
tar -xzf "$archive" -C "$HOME/.local/bin" hunk
```

### Nix

The flake builds hunk from source instead of downloading a release archive.

```sh
nix profile add github:jprochazk/hunk
```

### Build from a checkout

Run `cargo build --release --locked` in this directory. The binary is
`target/release/hunk`. On Linux, the build needs pkg-config and the D-Bus
development files.

See [RELEASE.md](RELEASE.md) for the release process.

## Review a diff

```sh
hunk
hunk -r @-
hunk --patch changes.diff
git diff --cached | hunk --patch - > review.md
```

In a jj workspace, hunk runs `jj diff --git -r @` by default. In a Git
repository, hunk compares the working tree to HEAD and includes untracked
files unless Git ignores them. Hunk leaves the Git index unchanged.
Use `-r` to choose another revision. A range such as `-r main..HEAD`
shows only committed changes.

The diff pane shows all hunks in the selected file. You can scroll across
hunk boundaries or jump directly to a hunk. The UI shows complete lines as
they arrive, without waiting for the whole diff.

## Resume a review

Press `v` to mark a whole file or `r` to mark just the current hunk.
Neither key folds the hunk or moves the cursor. Press Space to fold or
expand a hunk without changing its review status.

When you reopen a review, hunk folds unchanged hunks that you marked.
The tree shows how many hunks you reviewed in each file. A search expands
the hunk that contains the match. Use `hunk --fresh` to start with every
hunk open and unmarked. This ignores earlier marks without deleting them.
Any new marks still save.

Hunk compares the path, file metadata, diff sides, and exact lines,
including context. Line numbers can change. Hunk distinguishes identical
changes in a file by their order. If the number of copies changes, hunk
leaves those copies open rather than guessing which ones you reviewed.
Binary files without a content diff keep their marks only until you quit.

Hunk keeps separate histories for each Git worktree and comparison base,
jj workspace and change ID, or GitHub repository and PR number. A patch
file uses its absolute path. Piped input uses the working directory.

Hunk stores fingerprints and timestamps in `$XDG_STATE_HOME/hunk`
(default: `~/.local/state/hunk`). It never saves source text or comments.
Concurrent sessions merge their changes without changing each other's
views. If two sessions change the same mark, the last write wins.
Daily cleanup removes marks unseen for 90 days and deletes empty histories.

## Review a pull request

```sh
hunk pr
hunk pr 42
hunk pr 42 -R owner/repo
```

Hunk prefers the GitHub remote named `origin`. Without a PR number, hunk
lists open PRs that request your review or that you authored. The picker
searches the inferred repository or all repositories if it finds no GitHub
remote. It requests up to 100 results per group.

Hunk checks `GH_TOKEN`, `GITHUB_TOKEN`, the GitHub CLI configuration, and
the system keyring. It does not run `gh`. Hunk streams the full diff from
GitHub while a separate request fetches PR details. Press `i` to see them.

## Pi extension

The `/review` command opens hunk from [Pi](https://pi.dev/). When you quit
with `q`, Pi appends your comments to the prompt editor without sending them.

Make sure that `hunk` is on your `PATH` before you start Pi. The following
command installs the extension, not the binary:

```sh
pi install git:github.com/jprochazk/hunk
```

In a running Pi session, run `/reload` to load the extension.

```text
/review
/review -r @-
/review pr
/review pr 42 -R owner/repo
```

With no arguments, `/review` runs `hunk -r @`. Otherwise, Pi passes your
arguments to hunk.

## Keys

| Keys | Action |
| --- | --- |
| `j` / `k`, `d` / `u` | Move by a line or half a page. |
| `h`, `Tab` | Focus the tree or switch panes. |
| `h` / `l`, `Enter` | Fold a directory, expand it, or open a file. |
| `[` / `]` | Jump to the previous or next hunk within the current file. |
| `n` / `N` | Open the next or previous file in the diff pane. During a search, move between matches instead. |
| `<` / `>`, `0` | Scroll horizontally or reset the scroll position. |
| `v` | Toggle review for the whole file without moving the cursor. |
| `r` | Toggle review for the current hunk. |
| Space | Fold or expand the current hunk. |
| `f` | Filter paths by substring or glob, such as `*.rs` or `src/**/*.rs`. |
| `s` | Search the filtered diff. |
| `Esc` | End the search in either pane. In the tree, also clear the filter. |
| `V` | Start or cancel a range on the same side of a hunk. |
| `c` | Write or edit a comment below the selected line or range. |
| `x` | Delete the comment. |
| `Shift+Enter` | Insert a newline in a comment. If your terminal sends plain Enter instead, use `Ctrl+N`. |
| `Ctrl+U` | Clear the input. |
| `Enter`, `Ctrl+C` / `Esc` | Save or cancel the current input. |
| `?` | Show all keys. |
| `q`, `Q` then `y` | Print comments and quit, or confirm that you want to discard them. |

Comments stay in memory until you quit. Hunk uses old line numbers for
deletions and new line numbers for additions and context.

```markdown
## src/lib.rs:8-9 (-)
Why did we remove this check?

## src/lib.rs:12 (+)
Handle the empty input here.
```

## Verify

```sh
cargo test --release
cargo bench --bench parse
cargo build --release
python3 tests/terminal.py
```

The benchmark measures parsing, not the time that Git, jj, or GitHub takes
to produce a diff. The terminal test checks streaming, resizing, comment
editing, cancellation, and stdout. On Linux, it also checks idle CPU use.
