//! What tools\smoke-window.ps1 needs to look into the running app. Only in the
//! build it makes for itself (cargo feature "smoke-test"), never in the one
//! that people get. Any program could drive the page through this port and,
//! worse, name a program of its own in RGB_STUDIO_SETUP and
//! RGB_STUDIO_SETUP_SHA256, which the next update would then start as admin.

use rgb_core::updater::Installer;
use std::env;
use std::path::PathBuf;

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
