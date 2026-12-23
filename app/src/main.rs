#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod commands;
#[cfg(windows)]
mod events;
#[cfg(windows)]
mod hotkeys;
#[cfg(all(windows, feature = "smoke-test"))]
mod smoke;
#[cfg(windows)]
mod studio;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() {
    app::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("RGB Studio runs on Windows only.");
}

#[cfg(windows)]
mod app {
    use crate::{commands, studio, window};
    use rgb_core::settings::Shared;
    use rgb_core::store::Store;
    use rgb_studio_lib::launcher;
    use rgb_studio_lib::paths::{self, Paths};
    use std::path::PathBuf;
    use tauri::{Manager, RunEvent};
    use windows::core::w;
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    pub fn main() {
        launcher::forget_webview_settings(); // first, while there is one thread
        let data = paths::data_dir();
        log_panics(data.clone());
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let paths = Paths::new(exe);
        // Helpers start where we are, and Python looks for modules there first.
        // So not in a folder that other programs can write to, or that an
        // update has to replace.
        let _ = std::env::set_current_dir(paths::system());

        // Decides which copy of the app gets to run: this one, or an elevated
        // one started through the scheduled task.
        if paths.packaged() && !launcher::is_admin() {
            launcher::hand_off(&data, &paths.exe);
            return;
        }
        // SAFETY: takes a text. The taskbar groups by it, as before.
        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(w!("com.anthony.rgbstudio")) };

        // A second copy ends in `build`, before it has touched any file.
        let app = tauri::Builder::default()
            .plugin(tauri_plugin_single_instance::init(|app, _args, _dir| {
                window::show_again(app);
            }))
            .plugin(tauri_plugin_global_shortcut::Builder::new().build())
            .manage(studio::Progress::default())
            .invoke_handler(commands::handler())
            .build(tauri::generate_context!());
        let app = match app {
            Ok(app) => app,
            Err(e) => return studio::give_up(&data, &e.to_string()),
        };

        let shared = Shared::new(data.clone());
        app.manage(window::MainWindow::new(app.handle(), shared.clone()));
        // Started by the logon task? Stay in the tray - unless the user just
        // clicked the app and it was handed to the task.
        let hidden = std::env::args().any(|arg| arg == "--minimized")
            && !launcher::take_show_request(&data, launcher::now());
        let handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            // Its own task, so that a panic in it ends here too.
            let start = studio::start(handle, shared, paths, !hidden);
            let error = match tauri::async_runtime::spawn(start).await {
                Ok(Ok(())) => return,
                Ok(Err(e)) => e,
                Err(e) => e.to_string(),
            };
            studio::give_up(&data, &error);
            studio::end_process();
        });

        app.run(|app, event| match event {
            // It lives in the tray, also without a window.
            RunEvent::ExitRequested {
                code: None, api, ..
            } => api.prevent_exit(),
            // Windows is shutting down or the user logs off.
            RunEvent::Exit => studio::close_before_session_ends(app),
            _ => {}
        });
    }

    /// A panic in any thread or task is written to the log. Nobody sees the
    /// console of a windowed program.
    fn log_panics(data: PathBuf) {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            let store = Store { dir: data.clone() };
            let thread = std::thread::current();
            let name = thread.name().unwrap_or("?").to_string();
            store.log(&format!("panic in thread {name}: {panic}").replace('\n', " "));
            before(panic);
        }));
    }
}
