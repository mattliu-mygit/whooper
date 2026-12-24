//! Whooper's caches: values that take long to work out again from files, kept in
//! $XDG_CACHE_HOME/whooper/derived (default ~/.cache/whooper/derived), outside the state folder, so
//! writing them changes no file the page watches. A command uses a cached value only while what it
//! was worked out from is unchanged, so deleting the folder, as whooper cache clear does, loses
//! nothing but time.
//!
//! - Each review run's summary, which whooper status and whooper reviews read for every run
//!   (status::summarize): saved in one index file a state folder, each with the stamps of the run
//!   files it came from, and used only while those files, and which of them exist, are unchanged.
//! - The files that changed together with a review's files, which whooper show reads from 90 days
//!   of the repo's history (diff::co_change): keyed by the commit the history starts from, the
//!   start time, and the files, which no later fetch can change.
//!
//! Every key holds the stamp of the running bin/whooper, so a new build never uses a value an older
//! one worked out; the first command of a new build empties the folder.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::fsx::{self, Object};

/// The layout of the cache folder; a change to it empties the folder like a new build does.
const VERSION: u32 = 1;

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

/// The cache folder, emptied first when another build filled it, with the build; None when it cannot
/// be made, and then nothing is cached. Two builds at once, as while a new one replaces the old,
/// empty it in turn, which costs time but serves neither the other's values.
fn ready() -> Option<(PathBuf, String)> {
    let build = build()?;
    let folder = folder();
    let marker = folder.join("BUILD");
    if fs::read_to_string(&marker).ok().as_deref() != Some(build.as_str()) {
        let _ = fs::remove_dir_all(&folder);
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

/// Values worked out from the files of the folders under one base folder, such as each review
/// run's summary, saved in one file so a command reads them all at once: by folder name, each with
/// the stamps of the files it came from, those whose names names takes, which it is used with only
/// while they are unchanged.
pub struct Index {
    base: PathBuf,
    names: fn(&str) -> bool,
    /// The index file and the key it must hold, or None when nothing is cached.
    file: Option<(PathBuf, String)>,
    saved: Object,
    changed: bool,
}

impl Index {
    /// The index of the folders under base for kind, such as runs, whose values come from the files
    /// whose names names takes and from key, such as the schema the values were checked against. A missing or
    /// damaged index file, or one with another key, reads as empty.
    pub fn open(kind: &str, base: &Path, names: fn(&str) -> bool, key: &str) -> Index {
        let file = ready().map(|(folder, build)| {
            let place = fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
            (
                folder.join(format!(
                    "{kind}-{}.json",
                    &hash(&place.display().to_string())[..16]
                )),
                format!("{build} {key}"),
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

    /// The value for the folder name under base: the saved one while the stamps of its files are
    /// those it was saved with, else what make works out. make's value is saved with the stamps read
    /// before make read the files, so a write while make reads them, which changes a stamp, leaves a
    /// saved value that no later read uses.
    pub fn value(&mut self, name: &str, make: impl FnOnce() -> Value) -> Value {
        let folder = self.base.join(name);
        let Some(before) = self.file.as_ref().and_then(|_| self.stamps(&folder)) else {
            return make();
        };
        if let Some(Value::Object(saved)) = self.saved.get(name)
            && saved.get("stamps") == Some(&Value::Object(before.clone()))
            && let Some(value) = saved.get("value")
        {
            return value.clone();
        }
        let value = make();
        self.saved
            .insert(name.to_string(), json!({"stamps": before, "value": value}));
        self.changed = true;
        value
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
        let base = self.base.clone();
        self.saved.retain(|name, _| base.join(name).is_dir());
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
        let made = Cell::new(false);
        let run = base.join("run");
        let value = index(base, file, key).value("run", || {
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
        let (_tmp, base, file) = setup();
        let run = base.join("run");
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
