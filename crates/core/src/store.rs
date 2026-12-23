//! The JSON files and the log in the app's data folder. They keep the names and
//! layout of v1.1.1, so either version can read what the other wrote.

use serde_json::{Map, Value};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SETTINGS: &str = "settings.json";
pub const STATE: &str = "state.json";
pub const PROFILES: &str = "profiles.json";
pub const ZONES: &str = "zones.json";
pub const ZONE_FMT: &str = "zonefmt.json";

const LOG: &str = "app.log";
const LOG_LIMIT: u64 = 1024 * 1024;

/// For work with files, which can wait for a locked one.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        // The runtime is shutting down and will drop this task too.
        Err(_) => std::future::pending().await,
    }
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    /// For showing only: never fails, so a file that can't be read looks like
    /// an empty one. Never write back what this returns - use `try_read`.
    pub fn read(&self, file: &str) -> Map<String, Value> {
        self.try_read(file).unwrap_or_else(|e| {
            self.log(&format!("could not read {file}: {e}"));
            Map::new()
        })
    }

    /// For anything that saves the file again. Only a missing or damaged file
    /// reads as empty; an error means the content is unknown and must be left
    /// alone. A damaged file is first copied to `<file>.bad`.
    pub fn try_read(&self, file: &str) -> io::Result<Map<String, Value>> {
        let (map, note) = self.read_quietly(file)?;
        if let Some(note) = note {
            self.log(&note);
        }
        Ok(map)
    }

    /// `try_read` that hands back what there is to log, for a caller holding a
    /// lock.
    pub(crate) fn read_quietly(
        &self,
        file: &str,
    ) -> io::Result<(Map<String, Value>, Option<String>)> {
        let Some(bytes) = read_bytes(&self.dir.join(file))? else {
            return Ok((Map::new(), None));
        };
        if let Some(map) = parse(&bytes) {
            return Ok((map, None));
        }
        let kept = {
            let _lock = lock_writes();
            self.keep_damaged(file, &bytes)
        };
        let note = match kept {
            Ok(true) => Some(format!("{file} is damaged, kept a copy as {file}.bad")),
            Ok(false) => None, // copied on an earlier read
            Err(e) => Some(format!("{file} is damaged and could not be copied: {e}")),
        };
        Ok((Map::new(), note))
    }

    /// Replaces the file in one step: if anything fails the old one stays.
    pub fn write(&self, file: &str, v: &Value) -> io::Result<()> {
        let text = serde_json::to_string_pretty(v)?;
        // Two saves at once would share the temporary file.
        let _lock = lock_writes();
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(file);
        // A damaged file is the only copy of the user's setup until it is
        // copied, and one that can't be read might be damaged.
        if let Some(old) = read_bytes(&path)? {
            if parse(&old).is_none() {
                self.keep_damaged(file, &old)?;
            }
        }
        replace(&path, text.as_bytes())
    }

    /// Small rotating log. Logging must never break anything, so errors are
    /// dropped.
    pub fn log(&self, msg: &str) {
        let _ = self.append_log(msg);
    }

    fn append_log(&self, msg: &str) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(LOG);
        if fs::metadata(&path).is_ok_and(|m| m.len() > LOG_LIMIT) {
            fs::rename(&path, with_suffix(&path, ".old"))?;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let line = format!("{} {msg}\n", iso_time(now));
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(line.as_bytes())
    }

    /// Copies a damaged file's content to `<file>.bad`, unless it is there
    /// already. True if it had to be copied.
    fn keep_damaged(&self, file: &str, bytes: &[u8]) -> io::Result<bool> {
        let bad = with_suffix(&self.dir.join(file), ".bad");
        if fs::read(&bad).is_ok_and(|kept| kept == bytes) {
            return Ok(false);
        }
        replace(&bad, bytes)?;
        Ok(true)
    }
}

/// The file's content, or None if there is no file. Antivirus, backup and sync
/// tools hold files for a moment, so an error is retried for about 250 ms.
fn read_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut waits = [10, 20, 40, 80, 100].into_iter();
    loop {
        match fs::read(path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => match waits.next() {
                Some(ms) => thread::sleep(Duration::from_millis(ms)),
                None => return Err(e),
            },
        }
    }
}

fn lock_writes() -> MutexGuard<'static, ()> {
    static WRITES: Mutex<()> = Mutex::new(());
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every one of the files holds an object; anything else is damage.
fn parse(bytes: &[u8]) -> Option<Map<String, Value>> {
    // Bad UTF-8 is replaced, not refused, as Node did when reading these.
    match serde_json::from_str(&String::from_utf8_lossy(bytes)) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

/// Writes next to the target, gets it onto the disk, then renames over it.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = with_suffix(path, ".tmp");
    let written = File::create(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// UTC in the form of JavaScript's `toISOString`, from milliseconds since 1970.
fn iso_time(ms: u64) -> String {
    let secs = ms / 1000;
    // Days to a calendar date, counting years from March so that the leap day
    // comes last (Howard Hinnant's civil_from_days).
    let z = secs / 86_400 + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        secs / 3600 % 24,
        secs / 60 % 60,
        secs % 60,
        ms % 1000
    )
}

#[cfg(test)]
pub(crate) mod test_dir {
    use super::Store;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh data folder that goes away with the test.
    pub(crate) struct TestDir(pub(crate) Store);

    impl TestDir {
        pub(crate) fn new() -> TestDir {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("rgb-core-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TestDir(Store { dir })
        }

        pub(crate) fn put(&self, file: &str, text: &str) {
            std::fs::write(self.0.dir.join(file), text).unwrap();
        }

        pub(crate) fn text(&self, file: &str) -> String {
            std::fs::read_to_string(self.0.dir.join(file)).unwrap()
        }

        /// Puts something unreadable where the file should be: a folder gives
        /// a real read error.
        pub(crate) fn block(&self, file: &str) {
            std::fs::create_dir(self.0.dir.join(file)).unwrap();
        }

        /// Ends the error, leaving the real file.
        pub(crate) fn unblock(&self, file: &str, text: &str) {
            std::fs::remove_dir(self.0.dir.join(file)).unwrap();
            self.put(file, text);
        }

        /// A read error that clears by itself after a moment, as a short lock
        /// does. A link to a folder can be swapped for the file in one step, so
        /// the file is never seen as missing.
        #[cfg(unix)]
        pub(crate) fn block_briefly(&self, file: &str, text: &str) -> std::thread::JoinHandle<()> {
            let path = self.0.dir.join(file);
            std::os::unix::fs::symlink(&self.0.dir, &path).unwrap();
            let ready = self.0.dir.join("ready");
            std::fs::write(&ready, text).unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                std::fs::rename(ready, path).unwrap();
            })
        }

        pub(crate) fn has(&self, file: &str) -> bool {
            self.0.dir.join(file).exists()
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_dir::TestDir;
    use super::*;
    use serde_json::json;

    const FILES: [&str; 5] = [SETTINGS, STATE, PROFILES, ZONES, ZONE_FMT];

    #[test]
    fn file_names_are_those_of_v111() {
        assert_eq!(
            FILES,
            [
                "settings.json",
                "state.json",
                "profiles.json",
                "zones.json",
                "zonefmt.json"
            ]
        );
    }

    #[test]
    fn write_replaces_atomically() {
        let d = TestDir::new();
        d.0.write(STATE, &json!({"b": 1, "a": [2]})).unwrap();
        assert_eq!(d.text(STATE), "{\n  \"b\": 1,\n  \"a\": [\n    2\n  ]\n}");
        d.0.write(STATE, &json!({"c": 3})).unwrap();
        assert_eq!(d.text(STATE), "{\n  \"c\": 3\n}");
        assert!(!d.has("state.json.tmp"));
        assert!(!d.has("state.json.bad"));
    }

    #[test]
    fn failed_write_leaves_the_old_file() {
        let d = TestDir::new();
        d.put(STATE, "{\"a\":1}");
        // A folder in the way of the temporary file makes the save fail.
        std::fs::create_dir(d.0.dir.join("state.json.tmp")).unwrap();
        assert!(d.0.write(STATE, &json!({"a": 2})).is_err());
        assert_eq!(d.text(STATE), "{\"a\":1}");
    }

    #[test]
    fn write_creates_the_data_folder() {
        let d = TestDir::new();
        let store = Store {
            dir: d.0.dir.join("new"),
        };
        store.write(ZONES, &json!({})).unwrap();
        assert_eq!(d.text("new/zones.json"), "{}");
    }

    #[test]
    fn missing_file_reads_empty() {
        let d = TestDir::new();
        for file in FILES {
            assert!(d.0.read(file).is_empty());
            assert!(!d.has(&format!("{file}.bad")));
        }
    }

    #[test]
    fn damaged_file_is_kept_as_bad_and_defaults_used() {
        for file in FILES {
            for damaged in ["{\"a\": 1", "", "null", "[1]"] {
                let d = TestDir::new();
                d.put(file, damaged);
                assert!(d.0.read(file).is_empty(), "{file} {damaged:?}");
                assert_eq!(d.text(&format!("{file}.bad")), damaged);
                assert_eq!(d.text(file), damaged, "reading must not touch it");
                assert!(d.text("app.log").contains(&format!("{file}.bad")));
            }
        }
    }

    #[test]
    fn damaged_file_is_copied_before_it_is_overwritten() {
        let d = TestDir::new();
        d.put(PROFILES, "{oops");
        d.0.write(PROFILES, &json!({})).unwrap();
        assert_eq!(d.text("profiles.json.bad"), "{oops");
        assert_eq!(d.text(PROFILES), "{}");
    }

    #[test]
    fn damaged_file_stays_if_it_cannot_be_copied() {
        let d = TestDir::new();
        d.put(SETTINGS, "{oops");
        std::fs::create_dir(d.0.dir.join("settings.json.bad")).unwrap();
        assert!(d.0.read(SETTINGS).is_empty());
        assert!(d.0.write(SETTINGS, &json!({})).is_err());
        assert_eq!(d.text(SETTINGS), "{oops");
    }

    #[test]
    fn invalid_utf8_loads_as_it_did_in_v111() {
        let d = TestDir::new();
        std::fs::write(d.0.dir.join(ZONES), b"{\"a\":\"\xff\"}").unwrap();
        assert_eq!(d.0.read(ZONES)["a"], "\u{fffd}");
    }

    #[test]
    fn log_appends_dated_lines() {
        let d = TestDir::new();
        d.0.log("one");
        d.0.log("two");
        let text = d.text("app.log");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        // 2026-12-22T10:11:12.345Z one
        assert_eq!(&lines[0][24..], " one");
        assert_eq!(&lines[0][10..11], "T");
        assert_eq!(&lines[0][23..24], "Z");
    }

    #[test]
    fn timestamps_are_iso_8601() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_time(951_827_696_007), "2000-02-29T12:34:56.007Z");
        assert_eq!(iso_time(1_798_761_599_999), "2026-12-31T23:59:59.999Z");
    }

    #[test]
    fn log_rotates_at_1_mib() {
        let d = TestDir::new();
        d.put("app.log", &"x".repeat(1024 * 1024));
        d.0.log("still fits");
        assert!(!d.has("app.log.old"));
        d.0.log("next file");
        assert!(d.text("app.log.old").ends_with("still fits\n"));
        assert_eq!(d.text("app.log").lines().count(), 1);
    }
}
