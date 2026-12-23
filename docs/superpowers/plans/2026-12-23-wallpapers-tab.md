# Wallpapers Tab Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Wallpapers tab in RGB Studio that plays the user's Steam Workshop scenes, and their own files, behind the desktop icons.

**Architecture:** frame-rust's released player (`frame-tools.exe`) is bundled and run as a separate program, one per monitor. `crates/core` finds the wallpapers, keeps the choices and decides which players run; `app` starts them with the desktop user's rights and lists monitors; the page gets one more tab.

**Tech Stack:** Rust 1.92, Tauri 2.13, tokio, `windows` 0.62, plain HTML/JS, PowerShell 5.1.

**Spec:** `docs/superpowers/specs/2026-12-22-rust-port-design.md`, section "The Wallpapers tab".

## Global Constraints

- The player runs **as the normal user, never as admin**. If that isn't possible, it doesn't run and the tab says why. There is no fallback to our own rights.
- RGB Studio and frame-rust stay separate programs. No frame-rust code is copied into this repository. Its `LICENSE` and `THIRD_PARTY_NOTICES.txt` ship beside the player.
- Pinned: frame-rust `v2.5.1`, `frame-rust-v2.5.1-win64-portable.zip`, SHA-256 `931f03e4e3d58595538a6f61d12c617fbb5056b37596972105a68ae3c0d6c58c`. A mismatch stops the build.
- Wallpapers of the type `application` (programs) are never started, also not through a preset.
- Titles, paths and pictures of wallpapers come from strangers: escape them in the page, cap what is read (`project.json` 4 MiB, preview 16 MiB), and never leave a wallpaper's folder through its `file` or `preview` (`..`, absolute paths).
- No wallpaper runs until the user picks one. With none picked, no player process exists.
- Players end with RGB Studio, however it ends (`Job`).
- Everything v1.1.1 does keeps working when the player is missing or crashes.
- The page's window may be unloaded; wallpapers go on without it.
- Existing style of code, comments, log lines and page. English only. No new Rust dependency in `crates/core`.

## Review Focus

1. Steam on one drive, Workshop items on another, folder names with spaces and non-ASCII letters: they are found and they play.
2. A Workshop item that is deleted or half downloaded while it is picked: the tab says so, no restart loop, the other monitor goes on.
3. A monitor that is unplugged, or comes back with another `\\.\DISPLAYn`: its wallpaper returns to the same monitor.
4. Explorer isn't running yet when RGB Studio starts at logon, or restarts later: the wallpaper appears once it is there.
5. Wallpaper Engine itself is running: the tab says that both would draw on the desktop.

## Files

- `tools/update-wallpaper-player.ps1`: gets the player into `bin/frame-rust`.
- `crates/core/src/wallpapers/{mod,library,choice,players}.rs`: what there is, what is picked, what runs.
- `app/src/desktop_user.rs`: starts a program with the rights of the desktop's user.
- `app/src/monitors.rs`: monitors with a lasting id.
- `app/src/wallpapers.rs`: puts these together for the page and the rest of the app.
- `ui/index.html`, `ui/bridge.js`: the tab.
- `tools/smoke-wallpaper.ps1`: a look at it on a real Windows.

---

### Task 1: Get the player, and prove it can run without admin rights

The riskiest part first. If Step 5 fails, stop and report: the design needs another way.

**Files:**
- Create: `tools/update-wallpaper-player.ps1`, `app/src/desktop_user.rs`, `tools/smoke-wallpaper.ps1`
- Modify: `app/src/job.rs`, `app/src/lib.rs`, `app/Cargo.toml`, `tools/build.ps1`, `.github/workflows/windows.yml`, `Build RGB Studio.bat`, `Build Installer.bat`, `.gitignore`

**Interfaces:**
- Produces: `bin/frame-rust/` with `frame-tools.exe`, `libmpv-2.dll`, `LICENSE.txt`, `THIRD_PARTY_NOTICES.txt`.
- Produces: `desktop_user::start(exe: &Path, args: &[OsString], env: &[(OsString, OsString)], log: Option<&Path>, job: &Job) -> Result<Started, StartError>`, `env` on top of the user's own variables, the program's output going to `log`; `StartError::{NoDesktop, Failed(String)}` (`NoDesktop`: Explorer isn't there yet); `Started: Process + Send` with `async fn wait(&mut self) -> Option<i32>`, `fn kill(&mut self)`, killing on drop with all it started, `lowered: bool` (the desktop itself has admin rights, so the player had to be given less than it) and `log_error: Option<String>`.
- Produces: `desktop_user::command_line(exe: &Path, args: &[OsString]) -> OsString`, built everywhere.

- [ ] **Step 1: Write the failing tests** in `desktop_user.rs`: `command_line_quotes_as_windows_reads_it` (space, `"`, trailing `\`, empty argument, `ü`); on Windows `a_program_started_for_the_user_is_not_admin` (starts `whoami.exe /groups` with output to a file; the file has `S-1-16-8192` and not `S-1-16-12288`) and `it_ends_with_the_job`.
- [ ] **Step 2: Run them.** `cargo test -p rgb-studio --lib desktop_user` Expected: FAIL, nothing there yet.
- [ ] **Step 3: Implement.** The token of the process that owns `GetShellWindow`, `DuplicateTokenEx` to a primary one, `CreateEnvironmentBlock` for it, `CreateProcessWithTokenW` with `CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT`, add to the job, resume. A shell token that is elevated (Windows with UAC off) is first lowered: `CreateRestrictedToken` with `LUA_TOKEN`, then medium integrity; it is never used as it is. Folder: that of the exe.
- [ ] **Step 4: The download and the build.** `update-wallpaper-player.ps1` works like `update-openrgb.ps1`, checks the SHA-256 before unpacking, and keeps only the four files. `build.ps1 -Installer` stops without the player, as it does without OpenRGB; the two `.bat` files fetch it when it is missing.
- [ ] **Step 5: Prove it on Windows.** `smoke-wallpaper.ps1`, a job of its own in `windows.yml`: installs the app, starts the bundled player on a generated PNG through a hidden test entry of the smoke build, and checks that `frame-tools.exe` runs with medium integrity from an elevated app, that its window sits under `Progman` or `WorkerW`, and that it is gone when the app is killed. Saves a screenshot.
- [ ] **Step 6: Commit** `Bundle frame-rust's player and start it without admin rights`

### Task 2: Find the wallpapers

**Files:**
- Create: `crates/core/src/wallpapers/mod.rs`, `crates/core/src/wallpapers/library.rs`
- Modify: `crates/core/src/lib.rs`

**Interfaces:**
- Produces:

```rust
pub enum Kind { Scene, Video, Web, Live2d, Image, Application, Unknown }
pub struct Wallpaper {
    pub path: PathBuf,            // folder of a Workshop item, or the file
    pub title: String,
    pub kind: Kind,               // of a preset: that of what it is based on
    pub preview: Option<PathBuf>,
    pub workshop: bool,
    pub trouble: Option<String>,  // why it can't be played, for the user
    /// What the player is given. None if there is trouble. A video's or
    /// picture's file; else the item's folder, of a preset that of its base.
    pub play: Option<PathBuf>,
}
pub struct Library { pub engine: Option<PathBuf>, pub items: Vec<Wallpaper> }
/// `steam`: where Steam may be, the likeliest first. `own`: added by the user.
pub fn scan(steam: &[PathBuf], own: &[PathBuf]) -> Library;
/// One of them again, right before it starts.
pub fn look_at(path: &Path, engine: Option<&Path>) -> Wallpaper;
```

- `engine` is `<library>/steamapps/common/wallpaper_engine/assets` if it exists. Items are in `<library>/steamapps/workshop/content/431960/<id>` of **every** library in `steamapps/libraryfolders.vdf` and `config/libraryfolders.vdf`, and in the engine's `projects/myprojects`.

- [ ] **Step 1: Write the failing tests**, with folders made by the test: `finds_items_in_every_steam_library`; `engine_and_items_on_different_drives`; `reads_escaped_and_non_ascii_library_paths`; `project_json_with_comments_and_trailing_commas`; `kind_comes_from_the_file_if_the_type_is_missing`; `a_preset_is_what_it_is_based_on` (`dependency`; one level; missing base gives `trouble`); `a_scene_without_the_engine_says_so` (exact text: `Needs Wallpaper Engine installed through Steam`); `programs_can_not_be_played` (exact text: `This one is a program. RGB Studio doesn't run those.`), also through a preset; `file_and_preview_stay_in_the_folder`; `half_downloaded_items_say_so`; `a_damaged_item_does_not_hide_the_others`; `own_files_by_extension` (mp4 mkv webm mov avi gif, png jpg jpeg webp bmp, html htm, `.model3.json`); `sorted_by_title_without_case`.
- [ ] **Step 2: Run them.** `cargo test -p rgb-core wallpapers::library` Expected: FAIL to compile.
- [ ] **Step 3: Implement** `library.rs` with `std` and `serde_json` only.
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Commit** `Find Wallpaper Engine's Workshop items and the user's own files`

### Task 3: What is picked, and what runs

**Files:**
- Create: `crates/core/src/wallpapers/choice.rs`, `crates/core/src/wallpapers/players.rs`
- Modify: `crates/core/src/wallpapers/library.rs` (`pub fn engine(steam: &[PathBuf]) -> Option<PathBuf>`, taken out of `scan`)

**Interfaces:**
- Consumes: Task 2's `look_at`, `Shared::{settings, update_settings, emit, store}`.
- Produces, saved under `wallpapers` in `settings.json`, unknown keys kept:

```rust
pub struct Choice {
    pub own: Vec<PathBuf>,
    pub monitors: BTreeMap<String, PathBuf>, // by lasting id
    pub fps: u32,        // 30; 15, 30 or 60
    pub volume: u8,      // 50, at most 100
    pub muted: bool,     // true
    pub pause: bool,     // true: while an app is fullscreen or maximized
    pub at_startup: bool // true: show them again
}
pub struct Monitor { pub id: String, pub device: String, pub name: String, pub primary: bool }

#[async_trait]
pub trait Host: Send + Sync {
    fn monitors(&self) -> Vec<Monitor>;
    /// Wallpaper Engine's `assets`, asked before each start.
    fn engine(&self) -> Option<PathBuf>;
    /// `monitor`: its lasting id. The host keeps a log and a browser folder for each.
    async fn start(&self, monitor: &str, args: Vec<OsString>) -> Result<Box<dyn Player>, HostError>;
}
pub enum HostError { NotYet, Failed(String) }
#[async_trait]
pub trait Player: Send {
    async fn wait(&mut self) -> Option<i32>;
    fn kill(&mut self);
    /// After its end: why, for the user, if the host knows.
    fn why(&self) -> Option<String> { None }
}

impl Players {
    pub fn new(shared: Arc<Shared>, host: Arc<dyn Host>) -> Players;
    pub async fn begin(&self);           // once, when the app starts
    pub async fn apply(&self);           // after any change; safe to repeat
    pub async fn retry(&self, monitor: &str); // apply, and a failed one starts afresh
    pub async fn monitors_changed(&self); // apply, and those that failed get one more try, after 1 min, 10 min, then 1 h
    pub fn status(&self) -> Value;       // {monitors: {id: {path, state, error}}}
    pub async fn stop(&self);
}
```

- Arguments of a player, by the kind of the wallpaper. Never `run-wallpaper`: that one guesses the kind by itself, looks for a preset's base in its own way, and would run programs. All of them get `--no-tray --monitor <device>`, and `--no-pause` if `pause` is off.
  - Scene: `run-scene <play> --fps <n> --we-assets <engine>`, then `--mute` if muted, else `--volume <n>`.
  - Video: `run-video <play>`, `--volume <n> --unmute` if not muted (it is silent without). Picture: `run-video <play>`.
  - Web: `run-web <play> --fps <n>`, `--mute` if muted or the volume is 0.
  - Live2D: `run-live2d <play> --fps <n>`.
  - A preset of a scene or web page (`play` isn't `path`): also `--preset-dir <path>`.
  - `Application` and `Unknown`, or no `play`: no player at all.
  - The same item on several connected monitors: all but one are muted, whatever the setting. The primary one has the sound if it shows it; one that has failed only if there is no other.
- Between ending a player and starting the next one on the same monitor: 500 ms, as its browser helpers go a moment later.
- `begin`: with `at_startup` off it first empties `monitors` and saves that, so nothing comes back later either; then `apply`.
- `error` of a failure: the `trouble` of `look_at`, the text of `HostError::Failed`, or after three quick ends `why()`, else `The wallpaper player stopped (code <n>).`
- `state` is `playing`, `waiting` or `failed`. Event: `wallpapers-status`, the same value, on every change.

- [ ] **Step 1: Write the failing tests** with a fake `Host` and paused time: `nothing_picked_starts_nothing`; `one_player_per_monitor`; `arguments_of_each_kind` (the exact lists, muted and not); `a_preset_is_played_through_its_base`; `a_program_never_starts`; `only_what_changed_starts_again`; `a_player_that_ends_is_started_again_later` (after 2, 10, 60 s); `three_quick_ends_in_a_row_are_a_failure` (each under 30 s; then only a new `apply` with a change tries again); `one_monitor_failing_leaves_the_other`; `a_missing_monitor_is_waited_for_and_gets_its_wallpaper_back`; `the_same_monitor_under_another_device_name`; `waits_for_the_desktop` (`NotYet`: again every 2 s, not counted as a failure); `a_deleted_item_is_a_failure_with_its_reason`; `not_at_startup_if_switched_off`; `stop_ends_all_and_nothing_comes_back`; `bad_values_in_the_settings_become_the_defaults`.
- [ ] **Step 2: Run them.** `cargo test -p rgb-core wallpapers` Expected: FAIL to compile.
- [ ] **Step 3: Implement.** One task per monitor; `apply` compares arguments.
- [ ] **Step 4: Run them.** Expected: PASS.
- [ ] **Step 5: Commit** `Keep one wallpaper player running for each monitor`

### Task 4: Into the app

**Files:**
- Create: `app/src/monitors.rs`, `app/src/wallpapers.rs`
- Modify: `app/src/studio.rs`, `app/src/commands.rs`, `app/src/power.rs`, `app/capabilities/main.json`, `app/src/events.rs`, `ui/bridge.js`, `tests/ui/bridge.test.js`

**Interfaces:**
- Consumes: `desktop_user::start`, `Players`, `scan`.
- Produces for the page, all with `{ok, error}` as elsewhere: `window.rgb.wallpapers = { get(), scan(), set(partial), pick(monitorId, path|null), add(), remove(path), onStatus(cb) }`, commands `wallpapers_get|scan|set|pick|add|remove`. `get` and `scan` answer `{age: seconds since the library was read, engine: bool, engineRunning: bool, installed: bool, items: [{path, title, kind, preview, workshop, trouble}], monitors: [{id, name, primary}], choice, status}`. `monitorId` `null` means all monitors. `pick` calls `Players::retry`, so that a second click on a failed wallpaper tries again. `settings_set` drops the key `wallpapers`: only these commands change it.

- [ ] **Step 1: Write the failing tests:** in `bridge.test.js` the six calls with their arguments; in `app/src/wallpapers.rs` `pick_takes_only_what_the_library_has` and `one_with_trouble_is_not_picked`; in `monitors.rs` on Windows `every_monitor_has_an_id_and_a_name`.
- [ ] **Step 2: Run them.** `node --test tests/ui/bridge.test.js` and `cargo test -p rgb-studio --lib` Expected: FAIL.
- [ ] **Step 3: Implement.** Lasting id: `EnumDisplayDevicesW` with `EDD_GET_DEVICE_INTERFACE_NAME`. Steam: `HKCU\Software\Valve\Steam\SteamPath`, then `HKLM\SOFTWARE\WOW6432Node\Valve\Steam\InstallPath`. `power.rs` also tells of `WM_DISPLAYCHANGE`; 2 s after that and after waking up, `monitors_changed` runs. Previews go through `let_page_show`, one file at a time. `add` opens the file dialog. Players start after the lighting, and end in `Studio`'s shutdown before OpenRGB. Every monitor's player gets its own `WEBVIEW2_USER_DATA_FOLDER` in the user's `%LOCALAPPDATA%\rgb-studio` and its own log file: two players that share a browser folder share its process, and ending one blanks the other. A player that fails and was `lowered` says so: `Windows runs the desktop as administrator here, so the wallpaper can't be put behind the icons.` Else `why()` is the last line of its log that has `error` in it.
- [ ] **Step 4: Run them**, and `cargo clippy --workspace --all-targets -- -D warnings`. Expected: PASS.
- [ ] **Step 5: Commit** `Let the page pick wallpapers`

### Task 5: The tab

**Files:**
- Modify: `ui/index.html`, `tests/ui/page.spec.js`, `tests/ui/fake-app.js`

**Interfaces:** Consumes Task 4's `window.rgb.wallpapers`.

- [ ] **Step 1: Write the failing tests** in `page.spec.js`: `the tab lists wallpapers with picture, title and kind`; `a click plays it on the chosen monitor`; `the one that plays is marked, and can be stopped`; `one with trouble can't be clicked and says why`; `search and the kind filter`; `titles are text, not HTML`; `no Wallpaper Engine: says what works without it`; `Wallpaper Engine is running: says to quit it`; `volume, mute, frame rate, pause and startup are sent`; `a failure shows its reason`; `300 items stay quick` (pictures load only when seen).
- [ ] **Step 2: Run them.** `npx playwright test tests/ui/page.spec.js --trace off -g wallpaper` Expected: FAIL.
- [ ] **Step 3: Implement.** A nav button `Wallpapers` under `Peripherals`. From top to bottom: monitors as chips (`All monitors` first; hidden with one monitor), what plays now with `Stop`, search and the filter `All / Scenes / Videos / Web / Own files`, `Add file`, `Rescan`, the grid of cards. Below: volume, mute, frame rate `15 / 30 / 60`, `Pause while an app is fullscreen or maximized`, `Show again when RGB Studio starts`. Cards, chips and switches as on the other pages, in all six themes. The library is read when the tab is first opened. A later visit shows it at once and reads it again behind that, at most once a minute. A Workshop item counts as the one that plays if its folder's name (its Workshop id) is the same: a copy in another Steam library is the same item.
- [ ] **Step 4: Run them** and the whole page suite. Expected: PASS. Take pictures of the tab in two themes and at 1280×820 and the smallest window.
- [ ] **Step 5: Commit** `Add the Wallpapers tab`

### Task 6: Prove it on Windows, credits, installer

**Files:**
- Modify: `tools/smoke-wallpaper.ps1`, `tools/smoke-upgrade.ps1`, `README.md`, `app/installer/hooks.nsh`, `tools/diagnose.ps1`, `Cargo.toml` (version `1.3.0`)

- [ ] **Step 1: Extend `smoke-wallpaper.ps1`** to go through the page: a made-up Steam folder with two libraries and a video item, pick it, `playing`, still playing with the page unloaded, killed player comes back, stop leaves no `frame-tools.exe`, comes back after an app restart, everything ends with the app. A made scene of one picture with stock-free materials, if the player accepts one without the engine's files; if not, record that scenes are only tested on the user's PC.
- [ ] **Step 2: The installer** closes `frame-tools.exe` only if it runs from RGB Studio's folder; updating and uninstalling leave none behind. Checks for it in `smoke-upgrade.ps1`.
- [ ] **Step 3: `README.md`:** the tab, what needs Wallpaper Engine, frame-rust (GPL-3.0-only) and libmpv (LGPL-2.1) in the credits with links to their source.
- [ ] **Step 4: Run** the whole `Windows` workflow. Expected: every job green. Note the installer's size, and the memory of a player with a video.
- [ ] **Step 5: Commit** `Check the wallpapers on Windows and credit frame-rust`

## Not in this plan

Changing a Workshop item's own settings (colors, sliders), browsing or subscribing to the Workshop, playlists, streams, one wallpaper across several monitors.
