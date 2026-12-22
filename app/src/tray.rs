//! The icon next to the clock, where the app lives while its window is closed.

use crate::{studio, window};
use std::sync::{Mutex, PoisonError};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Wry};

const ID: &str = "main";
const OPEN: &str = "open";
const UPDATE: &str = "update";
const AUTO_START: &str = "auto-start";
const QUIT: &str = "quit";

/// What the menu shows that can change.
#[derive(Clone, PartialEq)]
pub struct Shown {
    /// The version of the update that can be installed.
    pub update: Option<String>,
    pub auto_start: bool,
}

pub struct Tray {
    app: AppHandle,
    icon: TrayIcon,
    shown: Mutex<Shown>,
}

impl Tray {
    /// Waits for the UI thread, as `show` does, so not to be called there.
    pub fn create(app: &AppHandle, shown: Shown) -> tauri::Result<Tray> {
        let mut icon = TrayIconBuilder::with_id(ID)
            .tooltip("RGB Studio")
            .menu(&menu(app, &shown)?)
            .show_menu_on_left_click(false)
            .on_menu_event(|app, event| match event.id().as_ref() {
                OPEN => window::show(app),
                UPDATE => studio::when_ready(app, |studio| async move {
                    studio.install_update().await;
                }),
                AUTO_START => studio::when_ready(app, |studio| async move {
                    studio.toggle_auto_start().await;
                }),
                QUIT => studio::quit(app),
                _ => {}
            })
            .on_tray_icon_event(|icon, event| {
                // Once per click, also for the second one of a double click.
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Down,
                    ..
                } = event
                {
                    window::toggle(icon.app_handle());
                }
            });
        if let Some(image) = app.default_window_icon() {
            icon = icon.icon(image.clone());
        }
        Ok(Tray {
            app: app.clone(),
            icon: icon.build(app)?,
            shown: Mutex::new(shown),
        })
    }

    /// A new menu, but only for a change: an open one would close. `read` is
    /// asked once it is its turn, so that the newest state wins.
    pub fn refresh(&self, read: impl FnOnce() -> Shown) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let now = read();
        if *shown == now {
            return;
        }
        if let Ok(menu) = menu(&self.app, &now) {
            let _ = self.icon.set_menu(Some(menu));
            *shown = now;
        }
    }

    /// Takes the icon away. Windows leaves it there after the end of a program
    /// until the mouse touches it.
    pub fn remove(&self) {
        let _ = self.icon.set_visible(false);
    }
}

fn menu(app: &AppHandle, shown: &Shown) -> tauri::Result<Menu<Wry>> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(app, &[&item(OPEN, "Open RGB Studio")?])?;
    if let Some(version) = &shown.update {
        menu.append(&item(UPDATE, &format!("Install update v{version}"))?)?;
    }
    menu.append_items(&[
        &PredefinedMenuItem::separator(app)?,
        &CheckMenuItem::with_id(
            app,
            AUTO_START,
            "Start with Windows",
            true,
            shown.auto_start,
            None::<&str>,
        )?,
        &PredefinedMenuItem::separator(app)?,
        &item(QUIT, "Quit RGB Studio")?,
    ])?;
    Ok(menu)
}
