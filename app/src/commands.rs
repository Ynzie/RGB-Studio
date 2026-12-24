//! What the page can ask for: one command for each channel it has always had.
//!
//! The answers keep their old shape, `{ok: false, error}` for a failure
//! included. All of them wait until the app has started.

use crate::studio::{ready, Studio, MOUSE_LIMIT};
use crate::window;
use rgb_core::effects;
use rgb_studio_lib::wallpapers::FILE_KINDS;
use rgb_studio_lib::{actions, net, paths};
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::async_runtime::spawn_blocking;
use tauri::ipc::{Invoke, InvokeBody};
use tauri::utils::config::Color;
use tauri::{command, AppHandle, Manager, Wry};
use tokio::sync::mpsc;

const SAVE_MOUSE_LIMIT: Duration = Duration::from_secs(60);
const KEYBOARD_LIMIT: Duration = Duration::from_secs(60);
const SAVE_KEYBOARD_LIMIT: Duration = Duration::from_secs(120);

/// These change the look and work with files. They are carried out one after
/// the other, in the order the page sent them: a slider sends dozens a second,
/// and the last one has to win.
const IN_ORDER: [&str; 5] = [
    "device_set_state",
    "device_apply_all",
    "settings_set",
    "profiles_save",
    "profiles_apply",
];

/// Runs on the UI thread, in the order of the page's calls. What the page isn't
/// allowed to call never gets here.
pub fn handler() -> impl Fn(Invoke<Wry>) -> bool + Send + Sync + 'static {
    let (queue, waiting) = mpsc::unbounded_channel();
    tauri::async_runtime::spawn(answer_in_order(waiting));
    let others: Box<dyn Fn(Invoke<Wry>) -> bool + Send + Sync> =
        Box::new(tauri::generate_handler![
            app_attach,
            app_info,
            app_open_logs,
            app_open_pawnio,
            app_titlebar,
            device_resize_zone,
            effects_list,
            giphy_download,
            hw_get,
            lcd_brightness,
            lcd_gif,
            lcd_image,
            lcd_info,
            lcd_init,
            lcd_liquid,
            lcd_orientation,
            lcd_overlay_get,
            lcd_overlay_run,
            lcd_overlay_set,
            lcd_pick_image,
            lcd_push_frame,
            lcd_ring,
            lcd_status,
            openrgb_connect,
            openrgb_refresh,
            periph_integrations,
            periph_kb_restore,
            periph_kb_save,
            periph_kb_scan,
            periph_live_dpi,
            periph_mouse_battery,
            periph_pick_app,
            periph_restore_mouse,
            periph_run_action,
            periph_save_mouse,
            periph_scan,
            profiles_load,
            sensors_get,
            settings_get,
            update_check,
            update_install,
            update_status,
            wallpapers_add,
            wallpapers_get,
            wallpapers_look,
            wallpapers_pick,
            wallpapers_remove,
            wallpapers_reset_look,
            wallpapers_scan,
            wallpapers_set,
            wallpapers_set_look,
            window_hide,
            window_keep_page,
            window_minimize,
            window_toggle_maximize,
            workshop_browse,
            workshop_open,
            workshop_subscribe,
            workshop_unsubscribe,
            zone_set_format,
            zones_auto_set,
        ]);
    move |invoke| {
        if IN_ORDER.contains(&invoke.message.command()) {
            queue.send(invoke).is_ok()
        } else {
            others(invoke)
        }
    }
}

async fn answer_in_order(mut waiting: mpsc::UnboundedReceiver<Invoke<Wry>>) {
    while let Some(Invoke {
        message, resolver, ..
    }) = waiting.recv().await
    {
        let studio = ready(message.webview_ref().app_handle()).await;
        let name = message.command().to_string();
        let args = match message.payload() {
            InvokeBody::Json(args) => args.clone(),
            InvokeBody::Raw(_) => Value::Null,
        };
        let answer = spawn_blocking(move || in_order(&studio, &name, &args)).await;
        resolver.resolve(answer.unwrap_or_else(failed));
    }
}

fn in_order(studio: &Arc<Studio>, name: &str, args: &Value) -> Value {
    let engine = &studio.engine;
    let partial = &args["partial"];
    let profile = args["name"].as_str().unwrap_or("");
    match name {
        "device_set_state" => engine.set_state(&key(&args["deviceId"]), partial),
        "device_apply_all" => engine.apply_all(partial),
        "settings_set" => studio.set_settings(partial),
        "profiles_save" => engine.save_profile(profile),
        "profiles_apply" => engine.apply_profile(profile),
        _ => failed(format!("Unknown command: {name}")),
    }
}

/// A device's id as the key it is saved under.
fn key(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_string)
}

fn failed(error: impl ToString) -> Value {
    json!({"ok": false, "error": error.to_string()})
}

/// A driver's answer, with `ok`.
fn answered(answer: Result<Value, String>) -> Value {
    match answer {
        Ok(mut answer) if answer.is_object() => {
            answer["ok"] = json!(true);
            answer
        }
        Ok(_) => json!({"ok": true}),
        Err(e) => failed(e),
    }
}

// ---------- the app ----------

/// Another one each time the app is started. The page keeps things with it that
/// hold until then.
static RUN: LazyLock<String> = LazyLock::new(|| {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_nanos().to_string()
});

/// Everything an opening page needs, at once.
#[command]
async fn app_attach(app: AppHandle) -> Value {
    let studio = ready(&app).await;
    json!({
        "version": version(&app),
        "run": *RUN,
        "engine": studio.engine.snapshot(),
        "settings": studio.engine.settings(),
        "hw": studio.hardware().to_json(),
        "update": studio.updater.status(),
        "lcd": studio.lcd.status(),
        "info": info(&studio),
    })
}

fn version(app: &AppHandle) -> String {
    app.package_info().version.to_string()
}

fn info(studio: &Studio) -> Value {
    let settings = studio.engine.settings();
    let own = settings["giphyKey"].as_str().filter(|key| !key.is_empty());
    json!({
        "giphyKey": own.unwrap_or(env!("GIPHY_KEY")),
        "version": version(&studio.app),
        "logs": studio.shared.store.dir.to_string_lossy(),
        "kraken": studio.special.ring_info(),
    })
}

#[command]
async fn app_info(app: AppHandle) -> Value {
    info(&*ready(&app).await)
}

#[command]
async fn app_open_logs(app: AppHandle) {
    let studio = ready(&app).await;
    let folder = studio.shared.store.dir.clone();
    explore(&studio, folder).await;
}

#[command]
async fn app_open_pawnio(app: AppHandle) {
    let studio = ready(&app).await;
    explore(&studio, "https://pawnio.eu".into()).await;
}

async fn explore(studio: &Studio, target: PathBuf) {
    let opened = spawn_blocking(move || actions::explore(target)).await;
    if let Ok(Err(e)) = opened {
        studio.log(format!("could not open explorer: {e}"));
    }
}

/// The page draws its own title bar; the window behind it gets the same color.
#[command]
async fn app_titlebar(app: AppHandle, bg: Option<String>) {
    let bg = bg.filter(|bg| bg.len() == 7 && bg.starts_with('#'));
    let color = bg.and_then(|bg| bg.parse::<Color>().ok());
    if let (Some(color), Some(window)) = (color, app.get_webview_window(window::LABEL)) {
        let _ = window.set_background_color(Some(color));
    }
}

#[command]
async fn window_minimize(app: AppHandle) {
    window::hide(&app); // to the tray, as always
}

#[command]
async fn window_hide(app: AppHandle) {
    window::hide(&app);
}

#[command]
async fn window_keep_page(app: AppHandle, keep: bool) {
    window::keep_page(&app, keep);
}

#[command]
async fn window_toggle_maximize(app: AppHandle) {
    if let Some(window) = app.get_webview_window(window::LABEL) {
        let _ = if window.is_maximized().unwrap_or(false) {
            window.unmaximize()
        } else {
            window.maximize()
        };
    }
}

#[command]
async fn settings_get(app: AppHandle) -> Value {
    ready(&app).await.engine.settings()
}

#[command]
async fn sensors_get(app: AppHandle) -> Value {
    ready(&app).await.sensors.to_json()
}

#[command]
async fn hw_get(app: AppHandle) -> Value {
    ready(&app).await.hardware().to_json()
}

#[command]
async fn update_status(app: AppHandle) -> Value {
    ready(&app).await.updater.status()
}

#[command]
async fn update_check(app: AppHandle) -> Value {
    ready(&app).await.updater.check(true).await
}

#[command]
async fn update_install(app: AppHandle) -> Value {
    let studio = ready(&app).await;
    studio.install_update().await;
    studio.updater.status()
}

// ---------- lighting ----------

/// OpenRGB is always the one on this PC, so there is nothing to choose.
#[command]
async fn openrgb_connect(app: AppHandle) -> Value {
    ready(&app).await.engine.connect().await
}

#[command]
async fn openrgb_refresh(app: AppHandle) -> Value {
    ready(&app).await.engine.refresh().await
}

#[command]
async fn effects_list() -> Value {
    json!(effects::list())
}

#[command]
async fn device_resize_zone(app: AppHandle, device_id: u32, zone_id: usize, size: f64) -> Value {
    let engine = &ready(&app).await.engine;
    engine.resize_zone(device_id, zone_id, size as i32).await
}

#[command]
async fn zones_auto_set(app: AppHandle, mode: Option<String>) -> Value {
    let mode = mode.unwrap_or("max".into());
    ready(&app).await.engine.auto_set_zones(&mode).await
}

#[command]
async fn zone_set_format(
    app: AppHandle,
    device_id: u32,
    zone_id: usize,
    format: String,
    physical: Option<f64>,
) -> Value {
    let engine = &ready(&app).await.engine;
    let physical = physical.unwrap_or(0.0);
    engine
        .set_zone_format(device_id, zone_id, &format, physical)
        .await
}

#[command]
async fn profiles_load(app: AppHandle) -> Value {
    let studio = ready(&app).await;
    let profiles = spawn_blocking(move || studio.engine.load_profiles()).await;
    profiles.unwrap_or_else(|_| json!({}))
}

// ---------- mouse and keyboard ----------

fn backups(studio: &Studio) -> Value {
    let folder = studio.shared.store.dir.join("peripheral-backups");
    json!(folder.to_string_lossy())
}

#[command]
async fn periph_scan(app: AppHandle) -> Value {
    let studio = ready(&app).await;
    answered(
        studio
            .mouse
            .request(json!({"cmd": "scan"}), MOUSE_LIMIT)
            .await,
    )
}

#[command]
async fn periph_save_mouse(app: AppHandle, id: Value, cfg: Option<Value>) -> Value {
    let studio = ready(&app).await;
    let mut msg = cfg.filter(Value::is_object).unwrap_or_else(|| json!({}));
    msg["cmd"] = json!("save");
    msg["id"] = id;
    msg["backupDir"] = backups(&studio);
    answered(studio.mouse.request(msg, SAVE_MOUSE_LIMIT).await)
}

#[command]
async fn periph_restore_mouse(app: AppHandle, id: Value) -> Value {
    let studio = ready(&app).await;
    let msg = json!({"cmd": "restore", "id": id, "backupDir": backups(&studio)});
    answered(studio.mouse.request(msg, SAVE_MOUSE_LIMIT).await)
}

#[command]
async fn periph_live_dpi(app: AppHandle, id: Value, dpi: Value) -> Value {
    answered(ready(&app).await.set_live_dpi(id, dpi).await)
}

/// Only reads. The page asks now and then.
#[command]
async fn periph_mouse_battery(app: AppHandle, id: Value) -> Value {
    let studio = ready(&app).await;
    let msg = json!({"cmd": "battery", "id": id});
    answered(studio.mouse.request(msg, MOUSE_LIMIT).await)
}

#[command]
async fn periph_kb_scan(app: AppHandle) -> Value {
    ask_keyboard(&app, json!({"cmd": "kb_scan"}), KEYBOARD_LIMIT).await
}

#[command]
async fn periph_kb_save(app: AppHandle, want: Option<Value>) -> Value {
    let want = want.unwrap_or_else(|| json!({}));
    let msg = json!({"cmd": "kb_save", "want": want});
    ask_keyboard(&app, msg, SAVE_KEYBOARD_LIMIT).await
}

#[command]
async fn periph_kb_restore(app: AppHandle) -> Value {
    ask_keyboard(&app, json!({"cmd": "kb_restore"}), SAVE_KEYBOARD_LIMIT).await
}

/// Goes through the keyboard's own driver process (it already holds the
/// keyboard for lighting).
async fn ask_keyboard(app: &AppHandle, mut msg: Value, limit: Duration) -> Value {
    let studio = ready(app).await;
    msg["backupDir"] = backups(&studio);
    answered(studio.special.ask_keyboard(msg, limit).await)
}

#[command]
async fn periph_integrations() -> Value {
    let found = spawn_blocking(|| actions::integrations(&paths::roaming(), &paths::local()));
    found.await.unwrap_or_else(|_| json!({}))
}

#[command]
async fn periph_run_action(app: AppHandle, act: Option<Value>) -> Value {
    let studio = ready(&app).await;
    let act = act.unwrap_or_default();
    match spawn_blocking(move || studio.run_action(&act)).await {
        Ok(true) => json!({"ok": true}),
        Ok(false) => failed("unknown action"),
        Err(e) => failed(e),
    }
}

#[command]
async fn periph_pick_app(app: AppHandle) -> Value {
    const APPS: [&str; 5] = ["exe", "lnk", "url", "bat", "cmd"];
    let dialog = rfd::FileDialog::new()
        .set_title("Choose an app, game or shortcut")
        .set_directory(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs")
        .add_filter("Apps and shortcuts", &APPS)
        .add_filter("Any file", &["*"]);
    let Some(path) = pick(&app, dialog).await else {
        return json!({"ok": false});
    };
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let known = APPS.iter().any(|app| extension.eq_ignore_ascii_case(app));
    let name = if known {
        path.file_stem()
    } else {
        path.file_name()
    };
    let name = name.unwrap_or_default().to_string_lossy();
    json!({"ok": true, "path": path.to_string_lossy(), "name": name})
}

/// None if the user picks nothing.
async fn pick(app: &AppHandle, dialog: rfd::FileDialog) -> Option<PathBuf> {
    ask_user(app, dialog, |dialog| dialog.pick_file()).await
}

async fn ask_user<T: Send + 'static>(
    app: &AppHandle,
    mut dialog: rfd::FileDialog,
    ask: impl FnOnce(rfd::FileDialog) -> Option<T> + Send + 'static,
) -> Option<T> {
    if let Some(window) = app.get_webview_window(window::LABEL) {
        dialog = dialog.set_parent(&window);
    }
    spawn_blocking(move || ask(dialog)).await.ok().flatten()
}

// ---------- wallpapers ----------

#[command]
async fn wallpapers_get(app: AppHandle) -> Value {
    ready(&app).await.wallpapers.get().await
}

#[command]
async fn wallpapers_scan(app: AppHandle) -> Value {
    ready(&app).await.wallpapers.scan().await
}

#[command]
async fn wallpapers_set(app: AppHandle, partial: Value) -> Value {
    ready(&app).await.wallpapers.set(&partial).await
}

/// No monitor: all of them. No path: nothing is shown there any more.
#[command]
async fn wallpapers_pick(
    app: AppHandle,
    monitor_id: Option<String>,
    path: Option<String>,
) -> Value {
    ready(&app).await.wallpapers.pick(monitor_id, path).await
}

#[command]
async fn wallpapers_add(app: AppHandle) -> Value {
    let studio = ready(&app).await;
    let all: Vec<&str> = FILE_KINDS
        .iter()
        .flat_map(|(_, all)| *all)
        .copied()
        .collect();
    let dialog = rfd::FileDialog::new()
        .set_title("Choose wallpapers")
        .add_filter("Wallpapers", &all);
    let dialog = FILE_KINDS
        .iter()
        .fold(dialog, |dialog, (kind, all)| dialog.add_filter(*kind, all));
    let files = ask_user(&app, dialog, |dialog| dialog.pick_files()).await;
    studio.wallpapers.add(files.unwrap_or_default()).await
}

#[command]
async fn wallpapers_remove(app: AppHandle, path: String) -> Value {
    ready(&app).await.wallpapers.remove(path).await
}

#[command]
async fn wallpapers_look(app: AppHandle, path: String) -> Value {
    ready(&app).await.wallpapers.look(path).await
}

#[command]
async fn wallpapers_set_look(app: AppHandle, path: String, change: Value) -> Value {
    ready(&app).await.wallpapers.set_look(path, change).await
}

#[command]
async fn wallpapers_reset_look(app: AppHandle, path: String, what: String) -> Value {
    ready(&app).await.wallpapers.reset_look(path, what).await
}

/// A page of Steam's Workshop.
#[command]
async fn workshop_browse(app: AppHandle, query: Value) -> Value {
    ready(&app).await.workshop.browse(&query).await
}

/// No id: the whole Workshop.
#[command]
async fn workshop_open(app: AppHandle, id: Option<String>) -> Value {
    ready(&app).await.workshop.open(id).await
}

#[command]
async fn workshop_subscribe(app: AppHandle, id: String) -> Value {
    ready(&app).await.workshop.subscribe(id).await
}

#[command]
async fn workshop_unsubscribe(app: AppHandle, id: String) -> Value {
    ready(&app).await.workshop.unsubscribe(id).await
}

// ---------- the cooler's screen ----------

async fn lcd(app: &AppHandle, name: &str, args: Value) -> Value {
    let studio = ready(app).await;
    match studio.hardware().no_kraken() {
        Some(why) => failed(why),
        None => studio.lcd.command(name, args).await,
    }
}

#[command]
async fn lcd_init(app: AppHandle) -> Value {
    lcd(&app, "init", json!([])).await
}

#[command]
async fn lcd_status(app: AppHandle) -> Value {
    lcd(&app, "status", json!([])).await
}

#[command]
async fn lcd_liquid(app: AppHandle) -> Value {
    lcd(&app, "liquid", json!([])).await
}

#[command]
async fn lcd_info(app: AppHandle) -> Value {
    lcd(&app, "info", json!([])).await
}

#[command]
async fn lcd_brightness(app: AppHandle, pct: Value) -> Value {
    lcd(&app, "brightness", json!([pct])).await
}

#[command]
async fn lcd_orientation(app: AppHandle, deg: Value) -> Value {
    lcd(&app, "orientation", json!([deg])).await
}

#[command]
async fn lcd_gif(app: AppHandle, path: Value) -> Value {
    lcd(&app, "gif", json!([path])).await
}

#[command]
async fn lcd_image(app: AppHandle, path: Value) -> Value {
    lcd(&app, "image", json!([path])).await
}

#[command]
async fn lcd_push_frame(app: AppHandle, data_url: Value) -> Value {
    lcd(&app, "pushFrame", json!([data_url])).await
}

#[command]
async fn lcd_ring(
    app: AppHandle,
    mode: Value,
    colors: Option<Value>,
    speed: Option<Value>,
) -> Value {
    lcd(&app, "ring", json!([mode, colors, speed])).await
}

#[command]
async fn lcd_overlay_get(app: AppHandle) -> Value {
    lcd(&app, "overlayGet", json!([])).await
}

#[command]
async fn lcd_overlay_set(
    app: AppHandle,
    layout: Option<Value>,
    show_media: Option<bool>,
    interval_ms: Option<f64>,
) -> Value {
    // What is left out stays as it is.
    let mut change = Map::new();
    change.extend(layout.map(|layout| ("layout".to_string(), layout)));
    change.extend(show_media.map(|show| ("showMedia".to_string(), json!(show))));
    change.extend(interval_ms.map(|ms| ("intervalMs".to_string(), json!(ms))));
    lcd(&app, "overlaySet", json!([change])).await
}

#[command]
async fn lcd_overlay_run(app: AppHandle, on: bool) -> Value {
    lcd(&app, "overlayRun", json!([{ "on": on }])).await
}

#[command]
async fn lcd_pick_image(app: AppHandle) -> Value {
    let studio = ready(&app).await;
    if let Some(why) = studio.hardware().no_kraken() {
        return failed(why);
    }
    let dialog = rfd::FileDialog::new()
        .set_title("Choose LCD image")
        .add_filter("Images", &["png", "jpg", "jpeg", "gif", "bmp"]);
    let Some(path) = pick(&app, dialog).await else {
        return failed("canceled");
    };
    let text = path.to_string_lossy();
    // No silent fallback: if the GIF path fails we want to SEE the error, not
    // quietly get the first frame as a static image.
    let kind = if text.to_lowercase().ends_with(".gif") {
        "gif"
    } else {
        "image"
    };
    let mut answer = lcd(&app, kind, json!([text])).await;
    if answer["ok"] == true {
        studio.let_page_show(&path);
        answer["path"] = json!(text);
    }
    answer
}

/// Downloads a GIF picked in the GIPHY search, to play it on the cooler.
#[command]
async fn giphy_download(app: AppHandle, url: String, id: Value) -> Value {
    let studio = ready(&app).await;
    let folder = studio.shared.store.dir.join("giphy");
    match net::download_gif(folder, &url, &key(&id)).await {
        Ok(path) => {
            studio.let_page_show(&path);
            json!({"ok": true, "path": path.to_string_lossy()})
        }
        Err(e) => failed(e),
    }
}
