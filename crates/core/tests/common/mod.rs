//! Helpers shared by the integration tests.
// Each test file uses its own part of these.
#![allow(dead_code)]

pub mod fake_openrgb;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

/// A fresh data folder that goes away with the test.
pub struct DataDir(pub PathBuf);

impl DataDir {
    pub fn new() -> DataDir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("rgb-core-it-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        DataDir(dir)
    }

    pub fn put(&self, file: &str, json: serde_json::Value) {
        std::fs::write(self.0.join(file), json.to_string()).unwrap();
    }

    /// The file's content, null if there is none.
    pub fn json(&self, file: &str) -> serde_json::Value {
        std::fs::read_to_string(self.0.join(file)).map_or(serde_json::Value::Null, |text| {
            serde_json::from_str(&text).unwrap()
        })
    }
}

impl Drop for DataDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
