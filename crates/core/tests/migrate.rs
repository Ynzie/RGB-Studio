//! The fixtures are Local Storage folders written by Electron 45 from a file://
//! page. In `latin1` and `utf16` the layout was overwritten in three sessions,
//! so older versions sit in table files and newer ones in the log. In `killed`
//! the app was killed right after writing.

mod common;

use common::DataDir;
use rgb_core::migrate::import_electron;
use rgb_core::settings::Shared;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SETTINGS: &str = "settings.json";
const KEY: &[u8] = b"_file://\0\x01lcdOverlayLayout.v1";

/// The newest layout of a fixture: `size` differs between all the writes.
fn layout(label: &str, size: u32) -> Value {
    json!({"elements": [
        {"type": "gauge", "metric": "liquid", "x": 320, "y": 320, "size": 270, "color": "#7c5cff", "max": 60},
        {"type": "metric", "metric": "liquid", "x": 320, "y": 350, "size": 150, "color": "#ffffff"},
        {"type": "text", "text": label, "x": 320, "y": 440, "size": size, "color": "#7c5cff"},
    ]})
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/electron-leveldb")
        .join(name)
}

fn storage(data: &DataDir) -> PathBuf {
    data.0.join("Local Storage/leveldb")
}

fn with_storage(name: &str) -> DataDir {
    let data = DataDir::new();
    fs::create_dir_all(storage(&data)).unwrap();
    for file in fs::read_dir(fixture(name)).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), storage(&data).join(file.file_name())).unwrap();
    }
    data
}

fn shared(data: &DataDir) -> Arc<Shared> {
    Shared::new(data.0.clone())
}

fn log(data: &DataDir) -> String {
    fs::read_to_string(data.0.join("app.log")).unwrap_or_default()
}

/// Nothing to take, and no reason to look again.
fn assert_given_up(data: &DataDir) {
    assert_eq!(import_electron(&shared(data)), Ok(false));
    let settings = data.json(SETTINGS);
    assert_eq!(settings["electronImported"], true);
    assert_eq!(settings.get("lcdOverlay"), None);
}

/// Every file of the folder with its content, by name.
fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|f| {
            let f = f.unwrap();
            let name = f.file_name().into_string().unwrap();
            (name, fs::read(f.path()).unwrap())
        })
        .collect();
    files.sort();
    files
}

#[test]
fn imports_the_layout() {
    for (name, label, size) in [
        ("latin1", "CAFÉ 25°", 49),
        ("utf16", "水温 ❄", 49),
        ("killed", "CAFÉ 25°", 46),
    ] {
        let data = with_storage(name);
        let shared = shared(&data);
        assert_eq!(import_electron(&shared), Ok(true), "{name}");
        let settings = data.json(SETTINGS);
        assert_eq!(settings["lcdOverlay"], layout(label, size), "{name}");
        assert_eq!(settings["electronImported"], true);
        // The theme is in settings.json already.
        assert_eq!(settings["theme"], "dark");
        assert_eq!(
            shared.settings.lock().unwrap().get()["lcdOverlay"],
            settings["lcdOverlay"]
        );
    }
}

#[test]
fn runs_once() {
    let data = with_storage("latin1");
    assert_eq!(import_electron(&shared(&data)), Ok(true));
    // Were it to look again, it would take this one.
    let mut settings = data.json(SETTINGS);
    settings.as_object_mut().unwrap().remove("lcdOverlay");
    data.put(SETTINGS, settings);
    assert_eq!(import_electron(&shared(&data)), Ok(false));
    assert_eq!(data.json(SETTINGS).get("lcdOverlay"), None);
}

#[test]
fn does_not_replace_an_existing_layout() {
    let data = with_storage("latin1");
    data.put(SETTINGS, json!({"lcdOverlay": {"elements": []}}));
    assert_eq!(import_electron(&shared(&data)), Ok(false));
    let settings = data.json(SETTINGS);
    assert_eq!(settings["lcdOverlay"], json!({"elements": []}));
    assert_eq!(settings["electronImported"], true);
}

#[test]
fn nothing_is_imported_while_the_settings_cannot_be_read() {
    let data = with_storage("latin1");
    fs::create_dir(data.0.join(SETTINGS)).unwrap();
    let shared = shared(&data);
    assert!(import_electron(&shared).is_err());
    assert_eq!(
        shared.settings.lock().unwrap().get().get("lcdOverlay"),
        None
    );

    // The file that was out of reach has a layout of its own.
    fs::remove_dir(data.0.join(SETTINGS)).unwrap();
    data.put(SETTINGS, json!({"lcdOverlay": {"elements": []}}));
    assert_eq!(import_electron(&shared), Ok(false));
    assert_eq!(data.json(SETTINGS)["lcdOverlay"], json!({"elements": []}));
}

#[test]
fn missing_or_damaged_storage_is_logged_and_skipped() {
    // No storage at all, as on a new computer: nothing worth a log line.
    let data = DataDir::new();
    assert_given_up(&data);
    assert_eq!(log(&data), "");

    // Storage without the layout.
    let data = DataDir::new();
    write_log(&data, &[(b"_file://\0\x01rgbTheme", Some(b"\x01dark"))]);
    assert_given_up(&data);

    // Files that are not what their names say.
    let data = DataDir::new();
    fs::create_dir_all(storage(&data)).unwrap();
    for name in ["000003.log", "000005.ldb"] {
        fs::write(storage(&data).join(name), [0x5a; 5000]).unwrap();
    }
    assert_given_up(&data);
    assert!(log(&data).contains("000005.ldb is damaged"));
    assert!(log(&data).contains("000003.log is damaged"));
}

#[test]
fn a_table_that_claims_an_absurd_size_is_only_damage() {
    let data = DataDir::new();
    fs::create_dir_all(storage(&data)).unwrap();
    let mut table = fs::read(fixture("latin1").join("000007.ldb")).unwrap();
    // The footer points at the index; make that 2^45 bytes long.
    let mut handles = vec![0, 10, 0];
    handles.extend([0x80; 6]);
    handles.push(0x08);
    handles.resize(40, 0);
    let footer = table.len() - 48;
    table[footer..footer + 40].copy_from_slice(&handles);
    fs::write(storage(&data).join("000007.ldb"), table).unwrap();
    assert_given_up(&data);
    assert!(log(&data).contains("000007.ldb is damaged"));
}

/// Damage anywhere must end in an answer, never in a crash.
#[test]
fn any_damaged_byte_or_cut_is_survived() {
    for file in ["000005.ldb", "000006.log", "000007.ldb"] {
        let original = fs::read(fixture("latin1").join(file)).unwrap();
        let data = DataDir::new();
        fs::create_dir_all(storage(&data)).unwrap();
        // Every part of the ends, where the indexes are, and samples between.
        let end = original.len();
        let places = (0..end).filter(|&i| i < 64 || i + 256 > end || i % 997 == 0);
        for place in places {
            for cut in [false, true] {
                let mut bytes = original.clone();
                if cut {
                    bytes.truncate(place);
                } else {
                    bytes[place] ^= 0xff;
                }
                fs::write(storage(&data).join(file), bytes).unwrap();
                let _ = fs::remove_file(data.0.join(SETTINGS));
                assert!(import_electron(&shared(&data)).is_ok(), "{file} {place}");
            }
        }
    }
}

#[test]
fn a_damaged_log_still_gives_an_older_layout() {
    let data = with_storage("latin1");
    let path = storage(&data).join("000006.log");
    let mut bytes = fs::read(&path).unwrap();
    bytes[10] ^= 0xff;
    fs::write(&path, bytes).unwrap();
    assert_eq!(import_electron(&shared(&data)), Ok(true));
    assert!(log(&data).contains("000006.log is damaged"));
}

#[test]
fn a_removed_layout_stays_removed() {
    let data = DataDir::new();
    write_log(&data, &[(KEY, Some(b"\x01{\"elements\":[]}")), (KEY, None)]);
    assert_given_up(&data);
}

#[test]
fn a_value_that_is_not_a_layout_is_logged_and_skipped() {
    for value in [
        &b"\x01not json"[..],
        b"\x01[1]",
        b"\x01{}",
        b"\x01{\"elements\":5}",
        b"\x02{\"elements\":[]}",
        b"\x00{\0x",
        b"",
    ] {
        let data = DataDir::new();
        write_log(&data, &[(KEY, Some(value))]);
        assert_given_up(&data);
        assert!(log(&data).contains("not imported"), "{value:?}");
    }
}

#[test]
fn only_the_pages_own_origin_and_key_count() {
    let value: &[u8] = b"\x01{\"elements\":[]}";
    let data = DataDir::new();
    write_log(
        &data,
        &[
            (
                b"_https://example.com\0\x01lcdOverlayLayout.v1",
                Some(value),
            ),
            (b"_file://\0\x01lcdOverlayLayout.v10", Some(value)),
        ],
    );
    assert_given_up(&data);
}

#[test]
fn an_error_that_may_pass_is_tried_again() {
    // Far more than the page could have stored.
    let data = with_storage("latin1");
    let huge = storage(&data).join("000009.ldb");
    fs::File::create(&huge)
        .unwrap()
        .set_len(65 * 1024 * 1024)
        .unwrap();
    assert!(import_electron(&shared(&data)).is_err());
    assert_eq!(data.json(SETTINGS).get("electronImported"), None);
    assert!(log(&data).contains("64 MB"));

    fs::remove_file(huge).unwrap();
    assert_eq!(import_electron(&shared(&data)), Ok(true));
}

/// A link to itself gives a real error that is not "there is nothing here".
#[cfg(unix)]
#[test]
fn storage_that_cannot_be_opened_is_tried_again() {
    let data = DataDir::new();
    fs::create_dir_all(data.0.join("Local Storage")).unwrap();
    std::os::unix::fs::symlink("leveldb", storage(&data)).unwrap();
    assert!(import_electron(&shared(&data)).is_err());
    assert_eq!(data.json(SETTINGS).get("electronImported"), None);
}

#[test]
fn leaves_the_original_files_untouched() {
    for name in ["latin1", "killed"] {
        let data = with_storage(name);
        let before = snapshot(&storage(&data));
        assert_eq!(import_electron(&shared(&data)), Ok(true));
        assert_eq!(snapshot(&storage(&data)), before);
    }
}

/// A write-ahead log with each entry written as a batch of its own.
fn write_log(data: &DataDir, entries: &[(&[u8], Option<&[u8]>)]) {
    let mut log = Vec::new();
    for (sequence, (key, value)) in entries.iter().enumerate() {
        let mut batch = (sequence as u64 + 1).to_le_bytes().to_vec();
        batch.extend(1u32.to_le_bytes());
        batch.push(u8::from(value.is_some()));
        for part in [Some(*key), *value].into_iter().flatten() {
            batch.push(u8::try_from(part.len()).ok().filter(|&n| n < 128).unwrap());
            batch.extend(part);
        }
        // One whole record: checksum, length, type.
        let mut checked = vec![1];
        checked.extend(&batch);
        log.extend(masked_crc32c(&checked).to_le_bytes());
        log.extend((batch.len() as u16).to_le_bytes());
        log.extend(checked);
    }
    fs::create_dir_all(storage(data)).unwrap();
    fs::write(storage(data).join("000003.log"), log).unwrap();
}

fn masked_crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0x82f6_3b78 * (crc & 1));
        }
    }
    (!crc).rotate_right(15).wrapping_add(0xa282_ead8)
}
