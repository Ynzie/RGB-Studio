//! The window. Closing or minimizing it only hides it, and the app goes on in
//! the tray. The page of a hidden window is unloaded after a while: it takes
//! more memory than all the rest.

use rgb_core::settings::Shared;
use rgb_studio_lib::bounds::{self, Bounds, Rect, Screen};
use rgb_studio_lib::launcher;
use rgb_studio_lib::unload::{Unload, Unloading};
use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tauri::utils::config::Color;
use tauri::webview::NewWindowResponse;
use tauri::{
    AppHandle, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::{sleep, timeout};

pub const LABEL: &str = "main";

pub struct MainWindow(Arc<Inner>);

struct Inner {
    app: AppHandle,
    shared: Arc<Shared>,
    /// Held while the window is shown, made or taken away.
    changing: AsyncMutex<()>,
    unloading: Unloading,
    /// Where the window was before it was taken away. Not kept for the next
    /// start of the app.
    last: Mutex<Option<Bounds>>,
}

impl MainWindow {
    pub fn new(app: &AppHandle, shared: Arc<Shared>) -> MainWindow {
        MainWindow(Arc::new(Inner {
            app: app.clone(),
            shared,
            changing: AsyncMutex::default(),
            unloading: Unloading::default(),
            last: Mutex::default(),
        }))
    }
}

fn inner(app: &AppHandle) -> Option<Arc<Inner>> {
    app.try_state::<MainWindow>().map(|window| window.0.clone())
}

/// Brings the window to the front, and makes it first if there is none.
pub fn show(app: &AppHandle) {
    if let Some(inner) = inner(app) {
        inner.unloading.shown();
        tauri::async_runtime::spawn(async move { inner.show().await });
    }
}

/// The app was opened again while it runs (Start menu, desktop, task).
pub fn show_again(app: &AppHandle) {
    if let Some(inner) = inner(app) {
        let data = inner.shared.store.dir.clone();
        // The hand-off has done its work.
        tauri::async_runtime::spawn_blocking(move || {
            launcher::take_show_request(&data, launcher::now())
        });
    }
    show(app);
}

/// A click on the tray icon.
pub fn toggle(app: &AppHandle) {
    if app.get_webview_window(LABEL).is_some_and(|w| is_open(&w)) {
        hide(app);
    } else {
        show(app);
    }
}

fn is_open(window: &WebviewWindow) -> bool {
    window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
}

pub fn hide(app: &AppHandle) {
    let (Some(inner), Some(window)) = (inner(app), app.get_webview_window(LABEL)) else {
        return;
    };
    let _ = window.hide();
    tell_page(&window);
    let turn = inner.unloading.hidden();
    tauri::async_runtime::spawn(async move { Unloading::wait(|| inner.unload(turn)).await });
}

/// Tells the page whether it can be seen (`document.hidden`): WebView2 doesn't
/// notice by itself that its window is hidden, and keeps drawing the page and
/// its pictures. Looks at the window only once it is its turn on the UI thread,
/// so that a page in view is never left hidden when both happen at once.
fn tell_page(window: &WebviewWindow) {
    let there = window.clone();
    let _ = window.run_on_main_thread(move || {
        let page: &tauri::Webview = there.as_ref();
        let _ = match there.is_visible() {
            Ok(false) => page.hide(),
            _ => page.show(),
        };
    });
}

/// The page has changes that aren't saved yet, or hasn't any more.
pub fn keep_page(app: &AppHandle, keep: bool) {
    if let Some(inner) = inner(app) {
        inner.unloading.keep(keep);
    }
}

impl Inner {
    async fn show(self: Arc<Self>) {
        let _changing = self.changing.lock().await;
        let inner = self.clone();
        // Both wait for the UI thread.
        let done = tauri::async_runtime::spawn_blocking(move || {
            if let Some(window) = inner.app.get_webview_window(LABEL) {
                let _ = window.unminimize();
                window.show()?;
                tell_page(&window);
                window.set_focus()
            } else {
                inner.create().map(drop)
            }
        });
        let error = match done.await {
            Ok(Ok(())) => return,
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        let shared = self.shared.clone();
        tauri::async_runtime::spawn_blocking(move || {
            shared
                .store
                .log(&format!("could not open the window: {error}"));
            crate::studio::tell_user(&format!("The window could not be opened: {error}"));
        });
    }

    async fn unload(&self, turn: u64) -> Unload {
        let _changing = self.changing.lock().await;
        let window = self.app.get_webview_window(LABEL);
        let open = window.as_ref().is_some_and(is_open);
        let answer = self.unloading.check(turn, open);
        let (Unload::Now, Some(window)) = (answer, window) else {
            return answer;
        };
        if let Some(bounds) = window.hwnd().ok().and_then(bounds::of) {
            *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(bounds);
        }
        let _ = window.destroy();
        // Until it is gone, a new one with its name can't be made.
        let gone = async {
            while self.app.get_webview_window(LABEL).is_some() {
                sleep(Duration::from_millis(20)).await;
            }
        };
        let _ = timeout(Duration::from_secs(10), gone).await;
        answer
    }

    fn create(&self) -> tauri::Result<WebviewWindow> {
        self.unloading.new_page();
        let background = {
            let settings = self.shared.settings.lock();
            let settings = settings.unwrap_or_else(PoisonError::into_inner);
            theme_background(settings.get().get("theme"))
        };
        let last = *self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let back = last.and_then(|last| Some((last.place(&self.screens())?, last.maximized)));
        let app = self.app.clone();
        let window = WebviewWindowBuilder::new(&self.app, LABEL, WebviewUrl::default());
        #[cfg(feature = "smoke-test")]
        let window = window.additional_browser_args(crate::smoke::BROWSER_ARGS);
        let window = window
            .title("RGB Studio")
            .inner_size(1280.0, 820.0)
            .center()
            .visible(back.is_none()) // or once it is in its place
            .decorations(false)
            .background_color(background)
            // The UI is one local page: it never navigates away, opens windows
            // or takes in files that are dropped on it.
            .on_navigation(is_our_page)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .disable_drag_drop_handler()
            .browser_accelerator_keys(cfg!(debug_assertions))
            .general_autofill_enabled(false)
            .build()?;
        let shared = self.shared.clone();
        window.with_webview(move |webview| {
            if let Err(e) = close_off(&webview.controller()) {
                tauri::async_runtime::spawn_blocking(move || {
                    shared.store.log(&format!("webview settings: {e}"));
                });
            }
        })?;
        window.on_window_event(move |event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                hide(&app);
            }
            WindowEvent::Resized(_) => {
                let window = app.get_webview_window(LABEL);
                if window.is_some_and(|w| w.is_minimized().unwrap_or(false)) {
                    hide(&app);
                }
            }
            _ => {}
        });
        if let Some((rect, maximized)) = back {
            let there = window.clone();
            window.run_on_main_thread(move || {
                let _ = there
                    .hwnd()
                    .map(|window| bounds::put(window, rect, maximized));
            })?;
            window.show()?;
            window.set_focus()?;
        }
        Ok(window)
    }

    /// The screens there are now, the main one first.
    fn screens(&self) -> Vec<Screen> {
        let all = self.app.available_monitors().unwrap_or_default();
        let mut screens: Vec<Screen> = all
            .iter()
            .map(|monitor| {
                let work = monitor.work_area();
                Screen {
                    work: Rect::new(
                        work.position.x,
                        work.position.y,
                        work.size.width as i32,
                        work.size.height as i32,
                    ),
                    scale: monitor.scale_factor(),
                }
            })
            .collect();
        // The main screen's corner is where Windows counts from.
        let main = all
            .iter()
            .position(|m| (m.position().x, m.position().y) == (0, 0));
        if let Some(main) = main {
            screens.swap(0, main);
        }
        screens
    }
}

/// What the page's own code can't be trusted to refuse: files dropped on it,
/// and the browser's menu with its "reload" and "save as".
fn close_off(
    controller: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
) -> windows::core::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller4;
    use windows::core::Interface;
    // SAFETY: called on the thread the webview belongs to.
    unsafe {
        let settings = controller.CoreWebView2()?.Settings()?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        controller
            .cast::<ICoreWebView2Controller4>()?
            .SetAllowExternalDrop(false)
    }
}

/// The address of the bundled page.
fn is_our_page(url: &Url) -> bool {
    let place = (url.scheme(), url.host_str(), url.port(), url.path());
    matches!(
        place,
        (
            "http" | "https",
            Some("tauri.localhost"),
            None,
            "/" | "/index.html"
        )
    )
}

/// The page's background in each theme, so that the window opens in it.
fn theme_background(theme: Option<&Value>) -> Color {
    let (r, g, b) = match theme.and_then(Value::as_str) {
        Some("kara") => (0x0c, 0x09, 0x11),
        Some("kaleb") => (0x0b, 0x09, 0x09),
        Some("james") => (0x08, 0x0c, 0x0a),
        Some("dnarte") => (0x07, 0x09, 0x0f),
        Some("medal") => (0x0a, 0x0b, 0x08),
        _ => (0x0b, 0x0b, 0x10), // ynzie
    };
    Color(r, g, b, 255)
}
