//! What tools\smoke-window.ps1 and tools\smoke-wallpaper.ps1 need to look into
//! the running app. Only in the build that is made for them (cargo feature
//! "smoke-test"), never in the one that people get. Any program could drive the
//! page through this port and, worse, name a program of its own in
//! RGB_STUDIO_SETUP and RGB_STUDIO_SETUP_SHA256, which the next update would then
//! start as admin.

use rgb_core::settings::Shared;
use rgb_core::updater::Installer;
use rgb_studio_lib::desktop_user::{self, StartError};
use rgb_studio_lib::job::Job;
use rgb_studio_lib::paths::Paths;
use std::env;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::async_runtime::{spawn, spawn_blocking};
use tokio::time::sleep;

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

/// Plays the wallpaper in RGB_STUDIO_WALLPAPER, if there is one. A player that
/// ends is started again, as it does when Explorer crashes.
pub fn play_wallpaper(shared: &Arc<Shared>, paths: &Paths, job: &Job) {
    let Some(wallpaper) = env::var_os("RGB_STUDIO_WALLPAPER") else {
        return;
    };
    let (shared, paths, job) = (shared.clone(), paths.clone(), job.clone());
    let data = shared.store.dir.clone();
    let log = move |line: &str| shared.store.log(&format!("wallpaper: {line}"));
    let start = move || {
        let player = paths.bundled("bin/frame-rust/frame-tools.exe");
        let player = player.ok_or(StartError::Failed("the player is missing".into()))?;
        let settings = data.join("wallpaper-player.json").into_os_string();
        let mut args: Vec<OsString> = vec!["run-wallpaper".into(), wallpaper.clone()];
        args.extend(["--no-tray".into(), "--config".into(), settings]);
        let rest = ["--monitor", r"\\.\DISPLAY1", "--fps", "30", "--mute"];
        args.extend(rest.map(OsString::from));
        desktop_user::start(&player, &args, Some(&data.join("wallpaper.log")), &job)
    };
    spawn(async move {
        let mut waiting = false;
        loop {
            let start = start.clone();
            match spawn_blocking(start).await {
                Ok(Ok(mut player)) => {
                    log(&format!("started, lowered: {}", player.lowered));
                    if let Some(e) = &player.log_error {
                        log(&format!("no log: {e}"));
                    }
                    let code = player.wait().await;
                    log(&format!("ended with {code:?}"));
                }
                Ok(Err(StartError::NoDesktop)) => {
                    if !std::mem::replace(&mut waiting, true) {
                        log("waiting for the desktop");
                    }
                }
                Ok(Err(StartError::Failed(e))) => return log(&e),
                Err(e) => return log(&e.to_string()),
            }
            sleep(Duration::from_secs(2)).await;
        }
    });
}
