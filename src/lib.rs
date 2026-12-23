use std::{borrow::Cow, ops::Range};

use memchr::memchr_iter;

#[derive(Default)]
pub struct Patch {
    bytes: Vec<u8>,
    pending: usize,
    old: u32,
    new: u32,
    remaining: (u32, u32),
    awaiting_header: bool,
    pub files: Vec<File>,
}

pub struct File {
    pub path: String,
    pub details: Vec<String>,
    pub hunks: Vec<Hunk>,
}

pub struct Hunk {
    pub header: String,
    pub rows: Vec<Row>,
    pub complete: bool,
}

pub struct Row {
    pub old: u32,
    pub new: u32,
    text: Range<usize>,
}

impl Row {
    pub fn location(&self) -> (char, u32) {
        if self.new == 0 {
            ('-', self.old)
        } else {
            ('+', self.new)
        }
    }
}

impl Patch {
    pub fn text(&self, row: &Row) -> Cow<'_, str> {
        let raw = self.raw(row);
        let text = raw.strip_suffix(b"\n").unwrap_or(raw);
        String::from_utf8_lossy(text.strip_suffix(b"\r").unwrap_or(text))
    }

    pub fn raw(&self, row: &Row) -> &[u8] {
        &self.bytes[row.text.clone()]
    }

    pub fn feed(&mut self, data: &[u8]) {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(data);
        for offset in memchr_iter(b'\n', data) {
            self.consume(start + offset);
        }
    }

    pub fn finish(&mut self) {
        if self.pending < self.bytes.len() {
            self.consume(self.bytes.len());
        }
    }

    pub fn add_untracked(&mut self, name: &str, mode: u32, content: Option<&[u8]>) {
        self.finish();
        self.file(display_path(name));
        let file = self.files.last_mut().unwrap();
        file.details.push(format!("new file mode {mode:o}"));
        let Some(content) = content else {
            file.details.push("Binary file".into());
            return;
        };
        if content.is_empty() {
            return;
        }

        let mut start = self.bytes.len();
        self.bytes.extend_from_slice(content);
        self.pending = self.bytes.len();
        let mut rows = Vec::new();
        for line in content.split_inclusive(|byte| *byte == b'\n') {
            rows.push(Row {
                old: 0,
                new: rows.len() as u32 + 1,
                text: start..start + line.len(),
            });
            start += line.len();
        }
        file.hunks.push(Hunk {
            header: format!("@@ -0,0 +1,{} @@", rows.len()),
            complete: true,
            rows,
        });
    }

    fn file(&mut self, path: String) {
        self.files.push(File {
            path,
            details: vec![],
            hunks: vec![],
        });
        self.remaining = (0, 0);
    }

    fn consume(&mut self, end: usize) {
        let start = self.pending;
        self.pending = end + 1;
        let raw = &self.bytes[start..end];
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let Some(&sign) = raw.first() else { return };
        if self.remaining != (0, 0) && matches!(sign, b' ' | b'-' | b'+') {
            let removed = sign != b'+';
            let added = sign != b'-';
            if (!removed || self.remaining.0 > 0) && (!added || self.remaining.1 > 0) {
                let hunk = self.files.last_mut().unwrap().hunks.last_mut().unwrap();
                hunk.rows.push(Row {
                    old: if removed { self.old } else { 0 },
                    new: if added { self.new } else { 0 },
                    text: start + 1..self.pending.min(self.bytes.len()),
                });
                self.old = self.old.saturating_add(removed as u32);
                self.new = self.new.saturating_add(added as u32);
                self.remaining.0 -= removed as u32;
                self.remaining.1 -= added as u32;
                hunk.complete = self.remaining == (0, 0);
                return;
            }
        }
        if raw.starts_with(b"\\ No newline at end of file") {
            if let Some(row) = self
                .files
                .last_mut()
                .and_then(|file| file.hunks.last_mut())
                .and_then(|hunk| hunk.rows.last_mut())
                && self.bytes[row.text.clone()].ends_with(b"\n")
            {
                row.text.end -= 1;
            }
            return;
        }
        let line = String::from_utf8_lossy(raw);
        if let Some(paths) = line.strip_prefix("diff --git ") {
            let target = paths
                .split_once(" \"b/")
                .map(|(_, tail)| format!("\"b/{tail}"))
                .or_else(|| paths.split_once(" b/").map(|(_, tail)| format!("b/{tail}")))
                .unwrap_or_else(|| paths.to_string());
            self.file(path(&target, true));
            self.awaiting_header = true;
        } else if let Some(source) = line.strip_prefix("--- ") {
            let source = path(source, true);
            if !self.awaiting_header {
                self.file(source);
            } else if source != "/dev/null" {
                self.files.last_mut().unwrap().path = source;
            }
            self.awaiting_header = false;
        } else if let Some(file) = self.files.last_mut() {
            if let Some(target) = line.strip_prefix("+++ ") {
                let target = path(target, true);
                if target != "/dev/null" {
                    file.path = target;
                }
            } else if let Some((old, new)) = header(&line) {
                self.old = old.0;
                self.new = new.0;
                self.remaining = (old.1, new.1);
                file.hunks.push(Hunk {
                    header: line.into_owned(),
                    complete: false,
                    rows: Vec::with_capacity(old.1.max(new.1).min(8192) as usize),
                });
            } else if [
                "rename ",
                "copy ",
                "old mode ",
                "new mode ",
                "new file ",
                "deleted file ",
                "Binary files ",
                "GIT binary patch",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
            {
                if let Some(target) = line
                    .strip_prefix("rename to ")
                    .or_else(|| line.strip_prefix("copy to "))
                {
                    file.path = path(target, false);
                }
                file.details.push(line.into_owned());
            }
        }
    }
}

fn header(line: &str) -> Option<((u32, u32), (u32, u32))> {
    fn range(text: &str) -> Option<(u32, u32)> {
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    }
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    Some((range(old)?, range(new)?))
}

fn path(raw: &str, prefixed: bool) -> String {
    let raw = raw.split('\t').next().unwrap();
    let decoded;
    let name = if let Some(quoted) = raw
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
    {
        let mut bytes = quoted.bytes().peekable();
        let mut output = Vec::new();
        while let Some(mut byte) = bytes.next() {
            if byte == b'\\' {
                byte = match bytes.next() {
                    Some(first @ b'0'..=b'3') => {
                        let mut value = first - b'0';
                        for _ in 0..2 {
                            if let Some(next) = bytes.next_if(|next| matches!(next, b'0'..=b'7')) {
                                value = value * 8 + (next - b'0');
                            }
                        }
                        value
                    }
                    Some(b't') => b'\t',
                    Some(b'n') => b'\n',
                    Some(b'r') => b'\r',
                    Some(other) => other,
                    None => break,
                };
            }
            output.push(byte);
        }
        decoded = String::from_utf8_lossy(&output).into_owned();
        &decoded
    } else {
        raw
    };
    let name = if prefixed {
        name.strip_prefix("a/")
            .or_else(|| name.strip_prefix("b/"))
            .unwrap_or(name)
    } else {
        name
    };
    display_path(name)
}

fn display_path(name: &str) -> String {
    let mut result = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_control() {
            result.extend(ch.escape_default());
        } else {
            result.push(ch);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_preserve_paths_and_line_numbers() {
        let data = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -3,2 +7,2 @@ fn\n--- hello\n+++ hi\n shared\n@@ -91 +95 @@\n-🦀\n\\ No newline at end of file\n+ok";
        for size in 1..=data.len() {
            let mut patch = Patch::default();
            for chunk in data.as_bytes().chunks(size) {
                patch.feed(chunk);
            }
            patch.finish();
            assert_eq!(patch.files.len(), 1);
            let hunks = &patch.files[0].hunks;
            assert_eq!(hunks[0].rows[0].location(), ('-', 3));
            assert_eq!(hunks[0].rows[1].location(), ('+', 7));
            assert_eq!(hunks[0].rows[2].old, 4);
            assert_eq!(hunks[0].rows[2].new, 8);
            assert_eq!(patch.text(&hunks[1].rows[0]), "🦀");
            assert_eq!(patch.text(&hunks[1].rows[1]), "ok");
        }
    }

    #[test]
    fn untracked_files_are_additions_with_literal_paths() {
        let mut patch = Patch::default();
        patch.feed(b"--- a/old\n+++ b/old\n@@ -1 +1 @@\n-old\n+new\n");
        patch.add_untracked("a/name\twith a tab", 0o100755, Some(b"first\r\n\nlast"));
        patch.add_untracked("empty", 0o100644, Some(b""));
        patch.add_untracked("binary", 0o100644, None);
        patch.finish();
        assert_eq!(patch.files[1].path, "a/name\\twith a tab");
        assert_eq!(patch.files[1].details[0], "new file mode 100755");
        let rows = &patch.files[1].hunks[0].rows;
        assert_eq!(rows.len(), 3);
        assert_eq!(patch.text(&rows[0]), "first");
        assert_eq!(patch.text(&rows[1]), "");
        assert_eq!(patch.text(&rows[2]), "last");
        assert_eq!(rows[2].location(), ('+', 3));
        assert!(patch.files[2].hunks.is_empty());
        assert!(patch.files[3].hunks.is_empty());
        assert_eq!(patch.files[3].details[1], "Binary file");
    }

    #[test]
    fn partial_add_delete_and_rename() {
        let mut patch = Patch::default();
        patch.feed(b"--- /dev/null\n+++ b/space name\t\n@@ -0,0 +1,2 @@\n+first\n+sec");
        assert_eq!(patch.files[0].path, "space name");
        assert_eq!(patch.files[0].hunks[0].rows.len(), 1);
        patch.feed(b"ond\n--- \"a/\\303\\251\"\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\ndiff --git a/old b/new\nrename from old\nrename to new\n");
        assert_eq!(patch.files[1].path, "é");
        assert_eq!(patch.files[2].path, "new");
        assert!(patch.files[2].hunks.is_empty());
    }
}
