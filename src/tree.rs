use globset::{GlobBuilder, GlobMatcher};
use hunk::File;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Tree {
    pub entries: Vec<Entry>,
    pub cursor: usize,
    pub top: usize,
    pub filter: String,
    matcher: Option<GlobMatcher>,
    folded: HashSet<String>,
    pub dirty: bool,
}

#[derive(Clone)]
pub struct Entry {
    pub path: String,
    pub file: Option<usize>,
    pub depth: usize,
}

#[derive(Default)]
struct Directory<'name> {
    children: HashMap<&'name str, Directory<'name>>,
    order: Vec<(&'name str, Option<usize>)>,
}

impl Directory<'_> {
    fn flatten(&self, prefix: &str, depth: usize, tree: &mut Tree) {
        for &(name, file) in &self.order {
            if file.is_some() {
                tree.entries.push(Entry {
                    path: format!("{prefix}{name}"),
                    file,
                    depth,
                });
            } else {
                let path = format!("{prefix}{name}/");
                tree.entries.push(Entry {
                    path: path.clone(),
                    file,
                    depth,
                });
                if !tree.folded.contains(&path) {
                    self.children[name].flatten(&path, depth + 1, tree);
                }
            }
        }
    }
}

impl Tree {
    pub fn set_filter(&mut self, value: &str) {
        self.filter = value.to_string();
        self.matcher = value
            .contains(['*', '?', '['])
            .then(|| {
                let pattern = if value.contains('/') {
                    value.to_string()
                } else {
                    format!("**/{value}")
                };
                GlobBuilder::new(&pattern)
                    .literal_separator(true)
                    .build()
                    .ok()
                    .map(|glob| glob.compile_matcher())
            })
            .flatten();
        self.dirty = true;
    }

    pub fn matches(&self, path: &str) -> bool {
        self.matcher.as_ref().map_or_else(
            || path.contains(&self.filter),
            |matcher| matcher.is_match(path),
        )
    }

    pub fn sync(&mut self, files: &[File], active: usize) {
        if !self.dirty {
            return;
        }
        let previous = self.entries.get(self.cursor).cloned();
        self.entries.clear();
        let mut root = Directory::default();
        for (index, file) in files.iter().enumerate() {
            if !self.matches(&file.path) {
                continue;
            }
            let mut dir = &mut root;
            let mut parts = file.path.split('/');
            let name = parts.next_back().unwrap();
            for component in parts {
                dir = dir.children.entry(component).or_insert_with(|| {
                    dir.order.push((component, None));
                    Directory::default()
                });
            }
            dir.order.push((name, Some(index)));
        }
        root.flatten("", 0, self);
        self.cursor = previous
            .as_ref()
            .and_then(|old| {
                self.entries.iter().position(|entry| {
                    if old.file.is_some() {
                        entry.file == old.file
                    } else {
                        entry.path == old.path
                    }
                })
            })
            .or_else(|| self.index(active))
            .unwrap_or_default();
        self.dirty = false;
    }

    pub fn index(&self, file: usize) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.file == Some(file))
    }

    pub fn closed(&self, entry: &Entry) -> bool {
        self.folded.contains(&entry.path)
    }

    pub fn toggle(&mut self, closing: Option<bool>) -> Option<usize> {
        let entry = self.entries.get(self.cursor)?;
        if let Some(file) = entry.file {
            if closing != Some(true) {
                return Some(file);
            }
        } else {
            let closed = self.closed(entry);
            if closing != Some(false) && !closed {
                self.folded.insert(entry.path.clone());
                self.dirty = true;
                return None;
            }
            if closing != Some(true) {
                if closed {
                    self.folded.remove(&entry.path);
                    self.dirty = true;
                } else {
                    self.cursor += 1;
                }
                return None;
            }
        }
        if let Some(parent) = self.entries[..self.cursor]
            .iter()
            .rposition(|item| item.depth < entry.depth)
        {
            self.cursor = parent;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_and_fold_keep_selection() {
        let files = ["src/ui/view.rs", "src/lib.rs", "README.md", "main.rs"].map(|path| File {
            path: path.to_owned(),
            hunks: vec![],
            details: vec![],
        });
        let mut tree = Tree::default();
        tree.set_filter("*.rs");
        tree.sync(&files, 1);
        assert_eq!(tree.entries.len(), 5);
        assert_eq!(tree.entries[tree.cursor].file, Some(1));
        tree.toggle(Some(true));
        tree.toggle(None);
        tree.sync(&files, 1);
        assert_eq!(tree.entries.len(), 2);
        assert_eq!(tree.entries[tree.cursor].path, "src/");
        tree.toggle(None);
        tree.set_filter("src/**/*.rs");
        tree.sync(&files, 1);
        assert_eq!(tree.entries.len(), 4);
        tree.set_filter(".md");
        tree.sync(&files, 1);
        assert_eq!(tree.entries[0].file, Some(2));
    }
}
