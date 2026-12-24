//! What tools\smoke-window.ps1 and tools\smoke-wallpaper.ps1 need to look into
//! the running app. Only in the build that is made for them (cargo feature
//! "smoke-test"), never in the one that people get. Any program could drive the
//! page through this port and, worse, name a program of its own in
//! RGB_STUDIO_SETUP and RGB_STUDIO_SETUP_SHA256, which the next update would then
//! start as admin.

use rgb_core::updater::Installer;
use rgb_core::wallpapers::players::Monitor;
use rgb_studio_lib::monitors;
use std::path::PathBuf;
use std::{env, fs};

/// The first two are what the window has without this.
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --autoplay-policy=no-user-gesture-required --remote-debugging-port=9222";

/// A version to compare the releases on GitHub with, so that there is an update.
pub fn version() -> Option<String> {
    env::var("RGB_STUDIO_VERSION").ok()
}

/// The installer to run once the one from GitHub was downloaded and checked:
/// the version under test isn't published yet.
pub fn installer(downloaded: Installer) -> Installer {
    let path = env::var("RGB_STUDIO_SETUP").map(PathBuf::from);
    let sha256 = env::var("RGB_STUDIO_SETUP_SHA256");
    match (path, sha256) {
        (Ok(path), Ok(sha256)) => Installer { path, sha256 },
        _ => downloaded,
    }
}

/// The monitors, and a second one as long as there is a file with the name in
/// RGB_STUDIO_SECOND_MONITOR. It is the first one again, under another id and
/// with the device name in that file. The player takes `\\.\display1` for the same
/// as `\\.\DISPLAY1`, so two players run at once on a machine with one monitor.
pub fn monitors() -> Vec<Monitor> {
    let mut all = monitors::list();
    let device = env::var_os("RGB_STUDIO_SECOND_MONITOR");
    let device = device.and_then(|file| fs::read_to_string(file).ok());
    if let Some(device) = device {
        let other_card = all.first().and_then(|first| first.other_card);
        all.push(Monitor {
            id: "second".into(),
            device,
            name: "Second monitor".into(),
            primary: false,
            other_card,
        });
    }
    all
}
