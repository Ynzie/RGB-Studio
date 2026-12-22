//! Takes over what the Electron app kept only in the browser's storage: the
//! layout of the LCD overlay. The rest is in the JSON files both apps share.

mod leveldb;

use crate::settings::{truthy, Shared};
use serde_json::{json, Map, Value};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::{SystemTime, UNIX_EPOCH};

const LAYOUT: &str = "lcdOverlay";
const DONE: &str = "electronImported";

/// localStorage's key for `lcdOverlayLayout.v1` of the file:// page: the
/// origin, then the key behind the byte that says it is Latin-1.
const KEY: &[u8] = b"_file://\0\x01lcdOverlayLayout.v1";

/// localStorage holds a few MB at most.
const LIMIT: u64 = 64 << 20;

/// Brings the overlay layout over into settings.json, once. True if a layout
/// was imported, false if there was nothing to do. An error means the files
/// could not be read just now: it is logged, and the next start tries again.
///
/// Reads and writes files, and must run before anything can save a layout.
pub fn import_electron(shared: &Shared) -> Result<bool, String> {
    import(shared).inspect_err(|e| {
        shared
            .store
            .log(&format!("LCD layout: not imported yet, {e}"));
    })
}

fn import(shared: &Shared) -> Result<bool, String> {
    // Settings that were not read may hold a layout, which a save would then
    // replace. Saving nothing reads them, if that works by now.
    if unread(shared) {
        shared.update_settings(&Map::new());
        if unread(shared) {
            return Err("settings.json could not be read".into());
        }
    }
    let (done, has_layout) = {
        let settings = shared
            .settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let map = settings.get();
        (
            map.get(DONE).is_some_and(truthy),
            map.get(LAYOUT).is_some_and(|l| !l.is_null()),
        )
    };
    if done {
        return Ok(false);
    }

    let layout = if has_layout {
        None
    } else {
        read_layout(shared)?
    };
    let imported = layout.is_some();
    let mut changes = Map::new();
    if let Some(layout) = layout {
        changes.insert(LAYOUT.into(), layout);
    }
    changes.insert(DONE.into(), json!(true));
    shared.update_settings(&changes);
    Ok(imported)
}

fn unread(shared: &Shared) -> bool {
    shared
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .unread()
}

/// The stored layout, or None if there is none to be had, now or later.
fn read_layout(shared: &Shared) -> Result<Option<Value>, String> {
    // Electron kept its storage in the data folder this app uses too.
    let original = shared.store.dir.join("Local Storage").join("leveldb");
    // Only a copy is opened, so the old app's files are never held or changed.
    let copy = TempDir::new().map_err(|e| format!("no temporary folder: {e}"))?;
    match copy_files(&original, &copy.0) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound && !original.exists() => return Ok(None),
        Err(e) => return Err(format!("the old app's storage could not be copied: {e}")),
    }
    let found = leveldb::find(&copy.0, KEY)
        .map_err(|e| format!("the copy of the old app's storage could not be read: {e}"))?;
    for damage in found.damage {
        shared.store.log(&format!("LCD layout: {damage}"));
    }
    let Some(stored) = found.value else {
        return Ok(None);
    };
    let layout = decode(&stored).and_then(|text| serde_json::from_str::<Value>(&text).ok());
    match layout {
        Some(layout) if layout.get("elements").is_some_and(Value::is_array) => Ok(Some(layout)),
        _ => {
            shared
                .store
                .log("LCD layout: what the old app stored is not a layout, not imported");
            Ok(None)
        }
    }
}

/// A localStorage value: one byte for the encoding, then the text.
fn decode(stored: &[u8]) -> Option<String> {
    match stored.split_first()? {
        (0, text) if text.len() % 2 == 0 => {
            let units: Vec<u16> = text
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16(&units).ok()
        }
        (1, text) => Some(text.iter().map(|&byte| char::from(byte)).collect()),
        _ => None,
    }
}

/// Copies the database's files, all but the lock.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    let mut left = LIMIT;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        // The type of the entry itself: links are not followed.
        if !entry.file_type()?.is_file() || entry.file_name() == "LOCK" {
            continue;
        }
        let mut source = File::open(entry.path())?.take(left + 1);
        let mut target = File::create(to.join(entry.file_name()))?;
        let copied = io::copy(&mut source, &mut target)?;
        left = left
            .checked_sub(copied)
            .ok_or_else(|| io::Error::other("it is larger than 64 MB"))?;
    }
    Ok(())
}

/// A new folder that is removed again, however the import ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> io::Result<TempDir> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!("rgb-studio-import-{}-{now}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Fails if it exists, so nothing of anyone else's is read or removed.
        fs::create_dir(&path)?;
        Ok(TempDir(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_temporary_copy_is_removed() {
        let dir = TempDir::new().unwrap();
        let path = dir.0.clone();
        fs::write(path.join("000003.log"), "x").unwrap();
        drop(dir);
        assert!(!path.exists());
    }
}
