//! Passes the app's events on to the page, under the names it has always known.

use rgb_core::settings::Shared;
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::error::RecvError;

/// From now on. Without a window they go nowhere: an opening page asks for
/// everything with `app_attach`.
pub fn forward(app: AppHandle, shared: &Shared) {
    let mut events = shared.events.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let _ = app.emit_to(crate::window::LABEL, event.name, event.payload);
                }
                Err(RecvError::Lagged(_)) => {} // newer ones follow
                Err(RecvError::Closed) => return,
            }
        }
    });
}
