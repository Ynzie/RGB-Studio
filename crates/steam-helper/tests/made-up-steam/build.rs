//! Builds the made-up `steam_api64.dll`, for the tests of the helper and of the app.

use std::path::Path;
use std::process::Command;

/// Puts it where a Wallpaper Engine in this folder has Valve's. `cfg` is one of
/// those that steam_api64.rs knows.
pub fn build(engine: &Path, cfg: Option<&str>) {
    let bin = engine.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let source = bin.join("steam_api64.rs");
    std::fs::write(&source, include_str!("steam_api64.rs")).unwrap();
    let mut rustc = Command::new(std::env::var_os("RUSTC").unwrap_or("rustc".into()));
    rustc.args(["--crate-type", "cdylib", "--edition", "2021"]);
    if let Some(cfg) = cfg {
        rustc.args(["--cfg", cfg]);
    }
    rustc.arg("-o").arg(bin.join("steam_api64.dll")).arg(source);
    let made = rustc.output().expect("this test needs rustc in PATH");
    let said = String::from_utf8_lossy(&made.stderr);
    assert!(made.status.success(), "{said}");
}
