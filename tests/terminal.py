"""Run with python3 tests/terminal.py after cargo build --release."""

import fcntl
import json
import os
from pathlib import Path
import pty
import select
import signal
import struct
import subprocess
import tempfile
import termios
import time


BINARY = Path(__file__).resolve().parents[1] / "target/release/hunk"


def resize(master, columns, rows):
    fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))


class Terminal:
    def __init__(self, *args, cwd=None, piped=False):
        self.out, write_fd = os.pipe()
        read_fd, self.pipe = os.pipe() if piped else (None, None)
        self.start = time.monotonic()
        self.pid, self.master = pty.fork()
        if self.pid == 0:
            resize(0, 100, 25)
            os.dup2(write_fd, 1)
            if piped:
                os.dup2(read_fd, 0)
            if cwd:
                os.chdir(cwd)
            os.execv(BINARY, [str(BINARY), *args])
        if piped:
            os.close(read_fd)
        os.close(write_fd)

    def send(self, keys):
        os.write(self.master, keys)

    def read(self, until, timeout=3):
        data = bytearray()
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if not select.select([self.master], [], [], max(0, deadline - time.monotonic()))[0]:
                break
            try:
                chunk = os.read(self.master, 65536)
            except OSError:
                break
            if not chunk:
                break
            data.extend(chunk)
            if until and until in data:
                break
        return bytes(data)

    def expect(self, value):
        data = self.read(value)
        assert value in data, data[-1200:]

    def quit(self):
        self.send(b"q")
        self.read(None, 1)
        deadline = time.monotonic() + 1
        while True:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                break
            if time.monotonic() >= deadline:
                os.kill(self.pid, signal.SIGKILL)
                os.waitpid(self.pid, 0)
                raise AssertionError("The reviewer did not exit.")
            time.sleep(0.005)
        assert status == 0, status
        return os.read(self.out, 65536)


def ticks(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().split()
    return int(fields[13]) + int(fields[14])


def check_git():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        subprocess.run(["git", "init", "-q", root], check=True)
        (root / ".gitignore").write_text("*.tmp\n")
        (root / "ignored.tmp").write_text("private\n")
        (root / ".git/info/exclude").write_text("excluded.txt\n")
        (root / "excluded.txt").write_text("excluded\n")
        (root / "docs").mkdir()
        (root / "docs/new file.md").write_text("first\nsecond\n")
        (root / "link").symlink_to("ignored.tmp")
        terminal = Terminal(cwd=root / "docs")
        tree = terminal.read(b"link")
        assert b"file.md" in tree and b"link" in tree
        assert b"ignored.tmp" not in tree and b"excluded.txt" not in tree
        terminal.send(b"ssecond\rcnote\r")
        assert terminal.quit() == b"## docs/new file.md:2 (+)\nnote\n"
        assert not (root / ".git/index").exists()

        subprocess.run(["git", "add", ".gitignore"], cwd=root, check=True)
        index = (root / ".git/index").read_bytes()
        terminal = Terminal("-r", "@", cwd=root)
        terminal.expect(b"link")
        terminal.send(b"sprivate\r")
        terminal.expect(b"match")
        terminal.send(b"signored.tmp\rcsymlink\r")
        assert terminal.quit() == b"## link:1 (+)\nsymlink\n"
        assert (root / ".git/index").read_bytes() == index


def check_reviews(state):
    patch = state / "example.diff"
    data = "--- a/demo.rs\n+++ b/demo.rs\n@@ -5 +5 @@\n-old\n+first\n@@ -40 +40 @@\n-previous\n+second\n"
    patch.write_text(data)
    first = Terminal("--patch", str(patch))
    second = Terminal("--patch", str(patch))
    for terminal in (first, second):
        terminal.expect(b"second")
    first.send(b"r")
    second.send(b"]r")
    first.expect("✓".encode())
    second.expect("✓".encode())
    deadline = time.monotonic() + 3
    while True:
        files = list((state / "hunk").glob("*.json"))
        if files and len(json.loads(files[0].read_text())["reviewed"]) == 2:
            break
        assert time.monotonic() < deadline, "Both marks should be on disk before either process exits."
        time.sleep(0.01)
    assert first.quit() == b""
    assert second.quit() == b""

    patch.write_text(data.replace("-5 +5", "-8 +8").replace("second", "edited"))
    fresh = Terminal("--fresh", "--patch", str(patch))
    fresh.expect(b"first")
    assert fresh.quit() == b""
    restored = Terminal("--patch", str(patch))
    screen = restored.read(b"edited") + restored.read(None, 0.05)
    assert b"edited" in screen and "▸".encode() in screen
    restored.send(b" ")
    restored.expect(b"first")
    restored.send(b"jcprivate\r")
    assert restored.quit() == b"## demo.rs:8 (+)\nprivate\n"
    record = json.loads(files[0].read_text())
    assert set(record) == {"version", "reviewed"}
    assert all(len(key) == 64 and isinstance(value, int) for key, value in record["reviewed"].items())


def check_stream():
    terminal = Terminal("--patch", "-", piped=True)
    os.write(terminal.pipe, b"diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -8,2 +8,2 @@\n-oldfirst\n")
    terminal.expect(b"oldfirst")
    print("First diff paint (ms):", (time.monotonic() - terminal.start)*1000)
    os.write(terminal.pipe, b"-oldsecond\n+newfirst\n+newsecond\n@@ -45 +45 @@\n-other\n+replacement\n")
    for number in range(100):
        name = f"lib/change{number}.py".encode()
        os.write(terminal.pipe, b"--- a/"+name+b"\n+++ b/"+name+b"\n@@ -0,0 +1,100 @@\n"+100*b"+added\n")
    os.close(terminal.pipe)
    terminal.expect(b"replacement")
    terminal.read(None, 0.1)
    if Path("/proc/self/stat").exists():
        before = ticks(terminal.pid)
        assert not terminal.read(None, 1), "The idle terminal redrew."
        assert ticks(terminal.pid) == before, "The idle process used CPU."
    start = time.monotonic()
    terminal.send(b"Vjcfirst note\r")
    terminal.expect(b"note")
    print("Range comment paint (ms):", (time.monotonic()-start)*1000)
    terminal.send(b"c edited\x1b[13;2ucontinued\rc ignore\x03\x03")
    terminal.expect(b"continued")
    resize(terminal.master, 145, 41)
    terminal.expect(b"oldfirst")
    terminal.send(b"f*.rs\r\tv]")
    terminal.expect(b"replacement")
    terminal.send(b"jcsecond note\rQn")
    output = terminal.quit()
    assert output == b"## src/main.rs:8-9 (-)\nfirst note edited\ncontinued\n\n## src/main.rs:45 (+)\nsecond note\n", output
    print("The PTY checks passed.")


def main():
    with tempfile.TemporaryDirectory() as state:
        os.environ["XDG_STATE_HOME"] = state
        check_reviews(Path(state))
        check_git()
        check_stream()


if __name__ == "__main__":
    main()
