//! Whooper's caches: values that take long to work out again from files, kept in
//! $XDG_CACHE_HOME/whooper/derived (default ~/.cache/whooper/derived), outside the state folder, so
//! writing them changes no file the page watches. A command uses a cached value only while what it
//! was worked out from is unchanged, so deleting the folder, as whooper cache clear does, loses
//! nothing but time.
//!
//! - Each review run's summary, which whooper status and whooper reviews read (status::summarize):
//!   saved in one index file a state folder, each with the stamps of the run files it came from, and
//!   used only while those files, and which of them exist, are unchanged.
//! - The files that changed together with a review's files, which whooper show reads from 90 days
//!   of the repo's history (diff::co_change): keyed by the commit the history starts from, the
//!   start time, and the files, which no later fetch can change.
//!
//! An index file (Index) names the version of what its values hold, such as status's
//! SUMMARY_VERSION, so a new build keeps it, and a change to how a value is worked out bumps that
//! version: reading every run again after each update took 11 s for 2,000 runs. Every other key
//! holds the stamp of the running bin/whooper, so a new build never uses such a value an older one
//! worked out; the first command of a new build deletes them, the index files apart.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fsx::{self, Object};

/// The layout of the cache folder; a change to it empties the folder, the index files too.
const VERSION: u32 = 2;

/// The folder under the cache folder that keeps the index files, which a new build keeps.
const INDEXES: &str = "index";

/// The cache folder.
pub fn folder() -> PathBuf {
    crate::config::xdg_dir("XDG_CACHE_HOME", ".cache").join("derived")
}

/// whooper cache clear: deletes the cache folder and says so.
pub fn clear() -> fsx::Result<()> {
    let folder = folder();
    match fs::remove_dir_all(&folder) {
        Ok(()) => println!("Deleted {}", folder.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("No cache at {}", folder.display())
        }
        Err(e) => crate::fail!("whooper cache clear: {}: {e}", folder.display()),
    }
    Ok(())
}

/// What tells a file's versions apart: its device and inode, which a file renamed into place changes,
/// its size, and its modification and change times in nanoseconds. Every write sets the change time
/// to the time of the write, and no program can set it back, so a rewrite of the same size within the
/// same second, even one that restores the modification time, still changes the stamp.
pub fn stamp(meta: &fs::Metadata) -> Value {
    let nanos = |seconds: i64, nanos: i64| i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
    json!([
        meta.dev(),
        meta.ino(),
        meta.size(),
        nanos(meta.mtime(), meta.mtime_nsec()).to_string(),
        nanos(meta.ctime(), meta.ctime_nsec()).to_string(),
    ])
}

/// The build every key names: VERSION and the stamp of the running bin/whooper, or None when it
/// cannot be read, and then nothing is cached.
fn build() -> Option<String> {
    let me = fs::metadata(fsx::me().ok()?).ok()?;
    Some(format!("{VERSION} {}", stamp(&me)))
}

/// The cache folder, with the build. When another build filled it, its build's values go first:
/// everything but the index files, which name their own version, or everything when the folder's
/// layout (VERSION) changed too. None when it cannot be made, and then nothing is cached. Two builds
/// at once, as while a new one replaces the old, empty it in turn, which costs time but serves
/// neither the other's values.
fn ready() -> Option<(PathBuf, String)> {
    let build = build()?;
    let folder = folder();
    let marker = folder.join("BUILD");
    let had = fs::read_to_string(&marker).unwrap_or_default();
    if had != build {
        let same_layout = had.split(' ').next() == build.split(' ').next();
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if same_layout && entry.file_name() == INDEXES {
                continue;
            }
            let path = entry.path();
            let _ = if entry.file_type().is_ok_and(|t| t.is_dir()) {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
        }
        fs::create_dir_all(&folder).ok()?;
        eevee_os::fs::write_atomic(&marker, build.as_bytes(), 0o600).ok()?;
    }
    Some((folder, build))
}

/// The SHA-256 of text in hex.
pub fn hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// The value saved for key under kind, such as co-change, or None. The saved file names its key
/// whole, so two keys whose hashes collide read as missing rather than as each other's.
pub fn get(kind: &str, key: &str) -> Option<Value> {
    let (folder, build) = ready()?;
    let saved = fsx::read_object(&folder.join(kind).join(format!("{}.json", hash(key))))?;
    (saved.get("build") == Some(&json!(build)) && saved.get("key") == Some(&json!(key)))
        .then(|| saved.get("value").cloned())
        .flatten()
}

/// Saves value for key under kind. A failure to save only loses the time it would have saved.
pub fn put(kind: &str, key: &str, value: &Value) {
    let Some((folder, build)) = ready() else {
        return;
    };
    let folder = folder.join(kind);
    if fs::create_dir_all(&folder).is_ok() {
        let _ = eevee_os::fs::write_atomic(
            &folder.join(format!("{}.json", hash(key))),
            json!({"build": build, "key": key, "value": value})
                .to_string()
                .as_bytes(),
            0o600,
        );
    }
}

/// How long after a folder changed its own stamp tells nothing: a change in the same tick of the
/// file system's clock as the one before it leaves the folder's times as they were.
const SETTLE_NS: i128 = 2_000_000_000;

/// Values worked out from the files of the folders under one base folder, such as each review
/// run's summary, saved in one file so a command reads them all at once: by folder name, each with
/// the stamps of the files it came from, those whose names names takes, which it is used with only
/// while they are unchanged.
///
/// A folder's listing tells which of those files exist, but listing 2,000 folders took most of a
/// status read, so each value also keeps the stamp of the folder itself: adding, removing, or
/// renaming a file in a folder changes the folder's times, so while its stamp is the saved one the
/// same files exist, and only those are checked, one stat each, for a rewrite in place. A folder
/// that changed less than SETTLE_NS before the stamp was read is listed again next time.
pub struct Index {
    base: PathBuf,
    names: fn(&str) -> bool,
    /// The index file and the key it must hold, or None when nothing is cached.
    file: Option<(PathBuf, String)>,
    saved: Object,
    changed: bool,
    /// The folders under base that exist, when the caller listed them (Index::keep), so writing the
    /// index drops the others without a stat each.
    listed: Option<std::collections::HashSet<String>>,
    /// SETTLE_NS, which the tests shorten.
    settle_ns: i128,
}

impl Index {
    /// The index of the folders under base for kind, such as runs, whose values come from the files
    /// whose names names takes and from key, which names what the values hold, such as their
    /// version and the schema they were checked against; a new build keeps it. A missing or damaged
    /// index file, or one with another key, reads as empty.
    pub fn open(kind: &str, base: &Path, names: fn(&str) -> bool, key: &str) -> Index {
        let file = ready().map(|(folder, _)| {
            let place = fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
            (
                folder.join(INDEXES).join(format!(
                    "{kind}-{}.json",
                    &hash(&place.display().to_string())[..16]
                )),
                format!("{VERSION} {key}"),
            )
        });
        Index::at(file, base, names)
    }

    /// The index in file, which must hold its key, of the folders under base, or one that caches
    /// nothing without a file.
    fn at(file: Option<(PathBuf, String)>, base: &Path, names: fn(&str) -> bool) -> Index {
        let saved = file
            .as_ref()
            .and_then(|(path, key)| {
                fsx::read_object(path).filter(|i| i.get("key") == Some(&json!(key)))
            })
            .and_then(|mut i| match i.remove("folders") {
                Some(Value::Object(folders)) => Some(folders),
                _ => None,
            })
            .unwrap_or_default();
        Index {
            base: base.to_path_buf(),
            names,
            file,
            saved,
            changed: false,
            listed: None,
            settle_ns: SETTLE_NS,
        }
    }

    /// The stamps of the files in folder whose names names takes, by name, read from its listing, or None when
    /// one of them is not a plain file, as a link, whose target's changes its stamp would not show.
    fn stamps(&self, folder: &Path) -> Option<Object> {
        let mut stamps = Object::new();
        for entry in fs::read_dir(folder).ok()? {
            let entry = entry.ok()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(self.names)(&name) {
                continue;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            stamps.insert(name, stamp(&meta));
        }
        Some(stamps)
    }

    /// Whether the files named in saved, stamps by name, are each still a plain file with that stamp.
    fn unchanged(folder: &Path, saved: &Object) -> bool {
        saved.iter().all(|(name, was)| {
            fs::symlink_metadata(folder.join(name))
                .is_ok_and(|meta| meta.is_file() && stamp(&meta) == *was)
        })
    }

    /// The stamp of folder itself, or null when it changed less than SETTLE_NS ago or can't be read,
    /// which no later stamp equals.
    fn folder_stamp(&self, folder: &Path) -> Value {
        let Ok(meta) = fs::metadata(folder) else {
            return Value::Null;
        };
        let nanos =
            |seconds: i64, nanos: i64| i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as i128);
        if now - nanos(meta.ctime(), meta.ctime_nsec()) < self.settle_ns
            || now - nanos(meta.mtime(), meta.mtime_nsec()) < self.settle_ns
        {
            return Value::Null;
        }
        stamp(&meta)
    }

    /// The value saved for the folder name under base, without checking its files, as for what no
    /// later write of them changes, such as the repo a review's run.json names; None when none is
    /// saved.
    pub fn saved(&self, name: &str) -> Option<&Value> {
        self.saved.get(name)?.get("value")
    }

    /// The value for the folder name under base: the saved one while the stamps of its files are
    /// those it was saved with, else what make works out. make's value is saved with the stamps read
    /// before make read the files, so a write while make reads them, which changes a stamp, leaves a
    /// saved value that no later read uses.
    pub fn value(&mut self, name: &str, make: impl FnOnce() -> Value) -> Value {
        if self.file.is_none() {
            return make();
        }
        let folder = self.base.join(name);
        let dir = self.folder_stamp(&folder);
        if let Some(Value::Object(saved)) = self.saved.get(name)
            && let (Some(Value::Object(stamps)), Some(value)) =
                (saved.get("stamps"), saved.get("value"))
            && !dir.is_null()
            && saved.get("folder") == Some(&dir)
            && Index::unchanged(&folder, stamps)
        {
            return value.clone();
        }
        let Some(before) = self.stamps(&folder) else {
            return make();
        };
        if let Some(Value::Object(saved)) = self.saved.get_mut(name)
            && saved.get("stamps") == Some(&Value::Object(before.clone()))
            && let Some(value) = saved.get("value").cloned()
        {
            if saved.get("folder") != Some(&dir) {
                saved.insert("folder".into(), dir);
                self.changed = true;
            }
            return value;
        }
        let value = make();
        self.saved.insert(
            name.to_string(),
            json!({"folder": dir, "stamps": before, "value": value}),
        );
        self.changed = true;
        value
    }

    /// Says which folders under base exist, as the caller's listing of base found them, so writing
    /// the index drops the values of the others.
    pub fn keep(&mut self, listed: std::collections::HashSet<String>) {
        self.listed = Some(listed);
    }
}

impl Drop for Index {
    /// Writes the index file when a value changed, leaving out folders that no longer exist. Of two
    /// commands that write it at once, the last one's file stays, and the values only the other saved
    /// are worked out again next time.
    fn drop(&mut self) {
        let Some((path, key)) = self.file.take().filter(|_| self.changed) else {
            return;
        };
        match &self.listed {
            Some(listed) => self.saved.retain(|name, _| listed.contains(name)),
            None => {
                let base = self.base.clone();
                self.saved.retain(|name, _| base.join(name).is_dir());
            }
        }
        if let Some(folder) = path.parent()
            && fs::create_dir_all(folder).is_ok()
        {
            let _ = eevee_os::fs::write_atomic(
                &path,
                json!({"key": key, "folders": self.saved})
                    .to_string()
                    .as_bytes(),
                0o600,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn summary_files(name: &str) -> bool {
        matches!(name, "a.json" | "b.json")
    }

    /// An index of the folders in a fresh folder, saved in index.json there, and the folder run with
    /// a.json in it.
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("runs");
        let run = base.join("run");
        fs::create_dir_all(&run).unwrap();
        fs::write(run.join("a.json"), "one").unwrap();
        let file = tmp.path().join("index.json");
        (tmp, base, file)
    }

    fn index(base: &Path, file: &Path, key: &str) -> Index {
        Index::at(
            Some((file.to_path_buf(), key.to_string())),
            base,
            summary_files,
        )
    }

    /// The value of run as the index gives it, working it out from a.json and b.json, and whether it
    /// had to.
    fn read(base: &Path, file: &Path, key: &str) -> (Value, bool) {
        read_settled(base, file, key, SETTLE_NS)
    }

    /// read with the folder's stamp trusted settle_ns after the folder changed: at 0, at once, so a
    /// read right after a change takes the saved value on the folder's stamp and its files' alone.
    fn read_settled(base: &Path, file: &Path, key: &str, settle_ns: i128) -> (Value, bool) {
        let made = Cell::new(false);
        let run = base.join("run");
        let mut index = index(base, file, key);
        index.settle_ns = settle_ns;
        let value = index.value("run", || {
            made.set(true);
            json!([
                fs::read_to_string(run.join("a.json")).ok(),
                fs::read_to_string(run.join("b.json")).ok()
            ])
        });
        (value, made.get())
    }

    #[test]
    fn a_saved_value_serves_until_one_of_its_files_changes_even_at_the_same_size_and_modification_time()
     {
        changes_show(SETTLE_NS);
    }

    #[test]
    fn a_folder_whose_stamp_is_saved_still_shows_each_change_of_its_files() {
        let (_tmp, base, file) = setup();
        read_settled(&base, &file, "k", 0);
        let saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert!(saved["folders"]["run"]["folder"].is_array(), "{saved}");
        changes_show(0);
    }

    /// Each change of run's files changes its value, and nothing else does, with the folder's stamp
    /// trusted settle_ns after it changed.
    fn changes_show(settle_ns: i128) {
        let (_tmp, base, file) = setup();
        let run = base.join("run");
        let read = |base: &Path, file: &Path, key: &str| read_settled(base, file, key, settle_ns);
        assert_eq!(read(&base, &file, "k"), (json!(["one", null]), true));
        assert_eq!(read(&base, &file, "k"), (json!(["one", null]), false));
        // Rewritten in place with the same size, and its modification time set back to what it was:
        // only the change time tells, and it does.
        let before = fs::metadata(run.join("a.json")).unwrap();
        fs::write(run.join("a.json"), "two").unwrap();
        let times = [
            libc::timespec {
                tv_sec: before.atime(),
                tv_nsec: before.atime_nsec(),
            },
            libc::timespec {
                tv_sec: before.mtime(),
                tv_nsec: before.mtime_nsec(),
            },
        ];
        let path = std::ffi::CString::new(run.join("a.json").to_str().unwrap()).unwrap();
        assert_eq!(
            unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), times.as_ptr(), 0) },
            0
        );
        let after = fs::metadata(run.join("a.json")).unwrap();
        assert_eq!(
            (after.len(), after.mtime(), after.mtime_nsec()),
            (before.len(), before.mtime(), before.mtime_nsec())
        );
        assert_eq!(read(&base, &file, "k"), (json!(["two", null]), true));
        // A file of the names that appears, or goes, changes the value too; another file does not.
        fs::write(run.join("b.json"), "b").unwrap();
        assert_eq!(read(&base, &file, "k"), (json!(["two", "b"]), true));
        fs::write(run.join("other.log"), "x").unwrap();
        assert_eq!(read(&base, &file, "k"), (json!(["two", "b"]), false));
        fs::remove_file(run.join("b.json")).unwrap();
        assert_eq!(read(&base, &file, "k"), (json!(["two", null]), true));
        // Renamed into place, a new inode.
        fs::write(run.join(".a.new"), "six").unwrap();
        fs::rename(run.join(".a.new"), run.join("a.json")).unwrap();
        assert_eq!(read(&base, &file, "k"), (json!(["six", null]), true));
    }

    #[test]
    fn a_value_whose_files_change_while_it_is_worked_out_is_worked_out_again_next_time() {
        let (_tmp, base, file) = setup();
        let run = base.join("run");
        // A review rewrites a.json after the index read its stamps and while make reads it.
        let value = index(&base, &file, "k").value("run", || {
            let read = fs::read_to_string(run.join("a.json")).unwrap();
            fs::write(run.join("a.json"), "newer").unwrap();
            json!([read, null])
        });
        assert_eq!(value, json!(["one", null]));
        assert_eq!(read(&base, &file, "k"), (json!(["newer", null]), true));
        assert_eq!(read(&base, &file, "k"), (json!(["newer", null]), false));
    }

    #[test]
    fn another_key_a_damaged_index_or_a_link_reads_nothing_saved() {
        let (_tmp, base, file) = setup();
        let run = base.join("run");
        assert!(read(&base, &file, "k").1);
        assert!(read(&base, &file, "other key").1);
        assert!(!read(&base, &file, "other key").1);
        fs::write(&file, "{not json").unwrap();
        assert_eq!(read(&base, &file, "k"), (json!(["one", null]), true));
        assert!(!read(&base, &file, "k").1);
        // A value saved for stamps that are not the files' reads as missing.
        let mut saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        saved["folders"]["run"]["stamps"]["a.json"] = json!([0, 0, 3, "0", "0"]);
        fs::write(&file, saved.to_string()).unwrap();
        assert!(read(&base, &file, "k").1);
        // A link's target can change without the link's stamp, so a folder with one is never saved.
        fs::remove_file(run.join("a.json")).unwrap();
        fs::write(base.join("target"), "one").unwrap();
        std::os::unix::fs::symlink(base.join("target"), run.join("a.json")).unwrap();
        assert!(read(&base, &file, "k").1);
        assert!(read(&base, &file, "k").1);
    }

    #[test]
    fn the_index_drops_the_folders_that_are_gone() {
        let (_tmp, base, file) = setup();
        fs::create_dir_all(base.join("gone")).unwrap();
        {
            let mut index = index(&base, &file, "k");
            index.value("run", || json!(1));
            index.value("gone", || json!(2));
        }
        fs::remove_dir_all(base.join("gone")).unwrap();
        fs::write(base.join("run/a.json"), "changed").unwrap();
        index(&base, &file, "k").value("run", || json!(3));
        let saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            saved["folders"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["run"]
        );
    }
}
