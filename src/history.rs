use std::{
    collections::{HashMap, HashSet},
    env, fs, io,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::Sender;

use crate::Message;

const DAY: u64 = 86_400;
const RETENTION: u64 = 90 * DAY;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn scope(parts: &[&[u8]]) -> String {
    let mut hash = blake3::Hasher::new();
    for part in parts {
        hash.update(&(part.len() as u64).to_le_bytes()).update(part);
    }
    hash.finalize().to_hex().to_string()
}

fn directory() -> Result<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .context("No state directory")?;
    Ok(base.join("hunk"))
}

#[derive(Serialize, Deserialize)]
struct Record {
    version: u8,
    reviewed: HashMap<String, u64>,
}

impl Record {
    fn read(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    reviewed: HashMap::new(),
                });
            }
            Err(error) => return Err(error.into()),
        };
        let record: Self = serde_json::from_slice(&bytes)?;
        ensure!(record.version == 1, "Unsupported review state version");
        Ok(record)
    }

    fn expire(&mut self, time: u64) {
        self.reviewed
            .retain(|_, seen| time.saturating_sub(*seen) < RETENTION);
    }

    fn save(&self, path: &Path) -> Result<()> {
        if self.reviewed.is_empty() {
            match fs::remove_file(path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                result => result?,
            }
        } else {
            let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            serde_json::to_writer(&mut temp, self)?;
            temp.persist(path)?;
        }
        Ok(())
    }
}

fn lock(dir: &Path) -> Result<fs::File> {
    fs::create_dir_all(dir)?;
    // The lock must survive replacement of individual state files.
    let file = fs::File::options()
        .create(true)
        .append(true)
        .open(dir.join(".lock"))?;
    file.lock()?;
    Ok(file)
}

fn collect(dir: &Path, time: u64) -> Result<()> {
    let _lock = lock(dir)?;
    let marker = dir.join(".gc");
    if let Some(last) = fs::read_to_string(&marker)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        && time.saturating_sub(last) < DAY
    {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json")
            || !path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| blake3::Hash::from_hex(stem).is_ok())
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let Ok(mut record) = Record::read(&path) else {
            continue;
        };
        let before = record.reviewed.len();
        record.expire(time);
        if record.reviewed.len() != before || before == 0 {
            record.save(&path)?;
        }
    }
    fs::write(marker, time.to_string())?;
    Ok(())
}

#[derive(Debug)]
pub enum Change {
    Set(String, bool),
    Seen(String),
}

fn update(path: &Path, changes: Vec<Change>, time: u64) -> Result<()> {
    let _lock = lock(path.parent().unwrap())?;
    let mut record = Record::read(path)?;
    record.expire(time);
    let mut changed = false;
    for change in changes {
        match change {
            Change::Set(key, true) => {
                record.reviewed.insert(key, time);
                changed = true;
            }
            Change::Set(key, false) => changed |= record.reviewed.remove(&key).is_some(),
            Change::Seen(key) => {
                // A stale snapshot must never bring back a mark removed in another terminal.
                if let Some(last) = record.reviewed.get_mut(&key)
                    && *last < time
                {
                    *last = time;
                    changed = true;
                }
            }
        }
    }
    if changed {
        record.save(path)?;
    }
    Ok(())
}

#[derive(Debug)]
pub struct History {
    pub saved: HashSet<String>,
    updates: Option<mpsc::Sender<Vec<Change>>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl History {
    pub fn open(dir: PathBuf, scope: String, fresh: bool, events: Sender<Message>) -> Result<Self> {
        let path = dir.join(format!("{scope}.json"));
        let saved = if fresh {
            HashSet::new()
        } else {
            let mut record = Record::read(&path)?;
            record.expire(now());
            record.reviewed.into_keys().collect()
        };
        let (updates, receiver) = mpsc::channel::<Vec<Change>>();
        let worker = thread::Builder::new()
            .name("review-state".into())
            .spawn(move || {
                if let Err(error) = collect(&dir, now()) {
                    let _ = events
                        .try_send(Message::Warning(format!("Review cleanup failed: {error}")));
                }
                while let Ok(mut changes) = receiver.recv() {
                    changes.extend(receiver.try_iter().flatten());
                    if let Err(error) = update(&path, changes, now()) {
                        let _ = events
                            .try_send(Message::Warning(format!("Could not save reviews: {error}")));
                        break;
                    }
                }
            })?;
        Ok(Self {
            saved,
            updates: Some(updates),
            worker: Some(worker),
        })
    }

    pub fn send(&self, changes: Vec<Change>) {
        if !changes.is_empty() {
            let _ = self.updates.as_ref().unwrap().send(changes);
        }
    }
}

impl Drop for History {
    fn drop(&mut self) {
        self.updates.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn start(scope: Result<String>, fresh: bool, events: &Sender<Message>) {
    let result = scope.and_then(|scope| History::open(directory()?, scope, fresh, events.clone()));
    let message = match result {
        Ok(history) => Message::History(history),
        Err(error) => Message::Warning(format!("Review history unavailable: {error}")),
    };
    let _ = events.blocking_send(message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gc_expires_only_inactive_marks_and_runs_once_a_day() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let first = dir.join(format!("{}.json", scope(&[b"first"])));
        let second = dir.join(format!("{}.json", scope(&[b"second"])));
        let unrelated = dir.join("other.json");
        fs::write(&unrelated, "{}").unwrap();
        let add = |name: &str| Change::Set(name.into(), true);
        update(&first, vec![add("old"), add("seen")], DAY).unwrap();
        update(&second, vec![add("stale")], DAY).unwrap();
        update(&first, vec![Change::Seen("seen".into())], 2 * DAY).unwrap();

        let time = DAY + RETENTION;
        collect(dir, time).unwrap();
        assert_eq!(
            Record::read(&first).unwrap().reviewed,
            HashMap::from([("seen".into(), 2 * DAY)])
        );
        assert!(!second.exists());
        assert!(unrelated.exists());
        collect(dir, time + 1).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".gc")).unwrap(),
            time.to_string()
        );
        collect(dir, time + DAY).unwrap();
        assert!(!first.exists());
    }

    #[test]
    fn writes_merge_under_one_lock_and_stale_touches_cannot_restore_marks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.json");
        thread::scope(|scope| {
            for index in 0..12 {
                let path = &path;
                scope.spawn(move || {
                    update(path, vec![Change::Set(index.to_string(), true)], 1).unwrap()
                });
            }
        });
        assert_eq!(Record::read(&path).unwrap().reviewed.len(), 12);
        update(&path, vec![Change::Set("0".into(), false)], 2).unwrap();
        update(
            &path,
            vec![Change::Seen("0".into()), Change::Seen("1".into())],
            3,
        )
        .unwrap();
        let state = Record::read(&path).unwrap();
        assert!(!state.reviewed.contains_key("0"));
        assert_eq!(state.reviewed["1"], 3);
    }
}
