//! The hotkeys that mouse buttons send, caught while the app runs in the tray.

use rgb_studio_lib::actions::{self, Action};
use std::sync::{Arc, Mutex, PoisonError};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

type Log = Arc<dyn Fn(String) + Send + Sync>;

pub struct Hotkeys {
    app: AppHandle,
    log: Log,
    registered: Mutex<Vec<String>>,
}

impl Hotkeys {
    pub fn new(app: AppHandle, log: Log) -> Hotkeys {
        Hotkeys {
            app,
            log,
            registered: Mutex::default(),
        }
    }

    /// These instead of the ones before. Waits for the UI thread, so it must not
    /// be called there. `read` gets the saved actions once it is their turn:
    /// that way the newest ones win.
    pub fn register(&self, read: impl FnOnce() -> Vec<(String, Action)>) {
        let mut registered = self
            .registered
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let hotkeys = self.app.global_shortcut();
        for keys in registered.drain(..) {
            let _ = hotkeys.unregister(keys.as_str());
        }
        for (keys, action) in read() {
            let name = action.name.clone();
            let log = self.log.clone();
            let run =
                move |_: &AppHandle, _: &_, event: tauri_plugin_global_shortcut::ShortcutEvent| {
                    if event.state == ShortcutState::Pressed {
                        let (action, log) = (action.clone(), log.clone());
                        tauri::async_runtime::spawn_blocking(move || open(&action, &log));
                    }
                };
            match hotkeys.on_shortcut(keys.as_str(), run) {
                Ok(()) => registered.push(keys),
                Err(e) => (self.log)(format!(
                    "hotkey {keys} for \"{name}\" is not available: {e}"
                )),
            }
        }
    }

    /// Opens the action's app or website, or logs why not. Blocks shortly.
    pub fn open(&self, action: &Action) {
        open(action, &self.log);
    }

    /// Never waits, as the UI thread may be waiting for us. If they are being
    /// registered just now they go with the process.
    pub fn stop(&self) {
        let Ok(mut registered) = self.registered.try_lock() else {
            return;
        };
        let registered = std::mem::take(&mut *registered);
        let app = self.app.clone();
        let _ = self.app.run_on_main_thread(move || {
            for keys in registered {
                let _ = app.global_shortcut().unregister(keys.as_str());
            }
        });
    }
}

fn open(action: &Action, log: &Log) {
    if let Err(e) = actions::open(action) {
        log(format!("action \"{}\" failed: {e}", action.name));
    }
}
