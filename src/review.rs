use std::collections::{HashMap, HashSet};

use hunk::Patch;

use crate::history::{self, Change, History};

fn fingerprints(patch: &Patch, index: usize) -> Vec<Option<String>> {
    let file = &patch.files[index];
    let mut base = blake3::Hasher::new();
    base.update(file.path.as_bytes()).update(b"\0");
    for detail in &file.details {
        base.update(detail.as_bytes()).update(b"\0");
    }
    if file.hunks.is_empty() {
        // A binary patch without contents cannot identify a particular version.
        if file.details.is_empty()
            || file
                .details
                .iter()
                .any(|line| line.starts_with("Binary") || line == "GIT binary patch")
        {
            return vec![None];
        }
        return vec![Some(base.finalize().to_hex().to_string())];
    }

    let mut keys = Vec::with_capacity(file.hunks.len());
    let mut counts = HashMap::new();
    for hunk in &file.hunks {
        if !hunk.complete || hunk.rows.is_empty() {
            keys.push(None);
            continue;
        }
        let mut hash = base.clone();
        for row in &hunk.rows {
            let side = match (row.old, row.new) {
                (0, _) => b'+',
                (_, 0) => b'-',
                _ => b' ',
            };
            let raw = patch.raw(row);
            hash.update(&[side])
                .update(&(raw.len() as u64).to_le_bytes())
                .update(raw);
        }
        let digest = hash.finalize();
        let count = counts.entry(digest).or_insert(0_u64);
        *count += 1;
        keys.push(Some((digest, *count)));
    }

    // Only repeated hunks need an ordinal. A different count invalidates the group.
    keys.into_iter()
        .map(|key| {
            let (digest, ordinal) = key?;
            let count = counts[&digest];
            if count == 1 {
                return Some(digest.to_hex().to_string());
            }
            Some(history::scope(&[
                b"repeated-hunk",
                digest.as_bytes(),
                &count.to_le_bytes(),
                &ordinal.to_le_bytes(),
            ]))
        })
        .collect()
}

#[derive(Default)]
struct FileReview {
    keys: Vec<Option<String>>,
    whole: Option<bool>,
    marks: HashMap<usize, bool>,
    folded: HashSet<usize>,
    opened: HashSet<usize>,
}

impl FileReview {
    fn marked(&self, hunk: usize) -> bool {
        self.marks
            .get(&hunk)
            .copied()
            .or(self.whole)
            .unwrap_or(false)
    }

    fn count(&self, total: usize) -> usize {
        if self.whole == Some(true) {
            total - self.marks.values().filter(|mark| !**mark).count()
        } else {
            self.marks.values().filter(|mark| **mark).count()
        }
    }
}

#[derive(Default)]
pub struct Reviews {
    pub history: Option<History>,
    files: HashMap<usize, FileReview>,
    ready: usize,
}

impl Reviews {
    // Wait for the next file or EOF to count all copies of each hunk.
    pub fn sync(&mut self, patch: &Patch, finished: bool) {
        let Some(history) = &self.history else { return };
        let end = patch.files.len().saturating_sub(usize::from(!finished));
        let mut changes = Vec::new();
        for index in self.ready..end {
            let file = self.files.entry(index).or_default();
            file.keys = fingerprints(patch, index);
            for (hunk, key) in file.keys.iter().enumerate() {
                let Some(key) = key else { continue };
                if let Some(mark) = file.marks.get(&hunk).copied().or(file.whole) {
                    changes.push(Change::Set(key.clone(), mark));
                } else if history.saved.contains(key) {
                    file.marks.insert(hunk, true);
                    if !file.opened.contains(&hunk) {
                        file.folded.insert(hunk);
                    }
                    changes.push(Change::Seen(key.clone()));
                }
            }
            file.opened.clear();
        }
        self.ready = end;
        history.send(changes);
    }

    pub fn count(&self, file: usize, total: usize) -> usize {
        self.files.get(&file).map_or(0, |state| state.count(total))
    }

    pub fn marked(&self, file: usize, hunk: usize) -> bool {
        self.files
            .get(&file)
            .is_some_and(|state| state.marked(hunk))
    }

    pub fn toggle_file(&mut self, index: usize, total: usize) {
        let file = self.files.entry(index).or_default();
        let mark = file.count(total) != total;
        if let Some(history) = &self.history {
            let changes = file
                .keys
                .iter()
                .enumerate()
                .filter(|(index, _)| file.marked(*index) != mark)
                .filter_map(|(_, key)| key.as_ref().map(|key| Change::Set(key.clone(), mark)))
                .collect();
            history.send(changes);
        }
        file.whole = Some(mark);
        file.marks.clear();
    }

    pub fn toggle_hunk(&mut self, index: usize, hunk: usize) {
        let file = self.files.entry(index).or_default();
        let mark = !file.marked(hunk);
        file.marks.insert(hunk, mark);
        if let Some(history) = &self.history
            && let Some(Some(key)) = file.keys.get(hunk)
        {
            history.send(vec![Change::Set(key.clone(), mark)]);
        }
    }

    pub fn folded(&self, file: usize, hunk: usize) -> bool {
        self.files
            .get(&file)
            .is_some_and(|state| state.folded.contains(&hunk))
    }

    pub fn fold(&mut self, file: usize, hunk: usize, closed: bool) {
        let state = self.files.entry(file).or_default();
        if closed {
            state.folded.insert(hunk);
        } else {
            state.folded.remove(&hunk);
            if file >= self.ready {
                state.opened.insert(hunk);
            }
        }
    }
}
