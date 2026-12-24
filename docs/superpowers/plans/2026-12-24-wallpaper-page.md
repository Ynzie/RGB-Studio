# Wallpapers Page Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Subscribe with one click, filter and sort like Wallpaper Engine, and edit the wallpaper that plays.

**Architecture:** `crates/core/src/wallpapers/workshop.rs` gets the filters as tags of Steam's address. A new `crates/core/src/wallpapers/look.rs` reads a wallpaper's own settings and makes the player's `settings.json`. A new small program `crates/steam-helper` (no admin manifest) talks to Steam; `app/src/steam.rs` starts it as the desktop's user and speaks to it in lines of text. The page gets a filter sidebar, an edit panel and a slim bar.

**Tech Stack:** as in 2026-12-23-wallpapers-tab.md. The helper loads the DLL with the `windows` crate that is there already. No other new dependency.

**Spec:** `docs/superpowers/specs/2026-12-24-wallpaper-page-design.md`

## Global Constraints

- Everything in "Rules", "Limits" and "What there won't be" of the spec, and the Global Constraints of `2026-12-23-workshop-browser.md` (hosts, caps, one request a second).
- No code is copied from anyone else.
- The player is frame-rust 3.1.0; its source is read for facts only (`v3.1.0` in the clone).
- Caps for a wallpaper's own settings: 200 of them, 200 options in a list, 200 characters a label, 1000 a text, `project.json` as large as the library reads it today.
- What was saved by 1.4.0 is taken over; an older version finds its own settings unharmed.
- Existing style of code, comments, log lines and page. English only. The repository is public.
- Version 1.5.0, raised in the last task only.

## Review Focus

1. Steam closes, crashes or signs out in the middle of a subscription: the card ends in a sentence or in "Play", never in "Subscribing" for good, and no helper is left running.
2. Many quick clicks: each item once, in order, one helper.
3. A wallpaper with odd settings (no type, wrong range, a color as text or as numbers, a condition nobody understands, hundreds of them, HTML in a label): shown as well as can be, never a broken page or a player that doesn't start.
4. A filter set that nothing matches: said so, with a button that resets the filters.
5. Changing a setting quickly while the player still starts: the last value counts, one restart.

---

### Task 1: Filters and sort orders, from Steam to the bridge

**Files:** Modify `crates/core/src/wallpapers/{workshop,library}.rs`, `app/src/{workshop,wallpapers}.rs`, `ui/bridge.js`; tests beside them.

**Interfaces:**
- Produces: `workshop.browse({search, sort, days, only:[...], types:[...], categories:[...], ratings:[...], resolutions:[...], genres:{wanted:[...], hidden:[...]}, page})`. `sort`: `trend|topRated|newest|updated|mostSubscribed|match`; `days`: 1, 7, 30, 90, 180, 365. Absent = the default of the spec. What isn't in the lists is dropped. The old form (`kind`, `adult`) is still understood.
- Produces: `workshop.filters()` or a constant in the answer of `library`: the lists of the spec with Steam's spelling, in groups, so that the page has no copy of its own.
- Produces: each item of `library` gets `tags: string[]`, `rating: string|null`, `customizable: bool`, `added`, `updated` (seconds) and `size` (bytes), each null if unknown. Size and time of a Workshop item come from Steam's `.acf`.

- [ ] **Step 1: Failing tests** for the address: defaults (only Everyone, no Application, no Asset, nothing about resolution), a group with one box off (`excludedtags[]`), a wanted and a hidden genre, all six time ranges, `updated`, `match` only with a search, nothing foreign passed on; for the library's new fields, with files that lack them.
- [ ] **Step 2: Build it.**
- [ ] **Step 3: The live check** reads Steam's own filter list from the page and compares every tag; one that differs is a failure if the page was read, a warning if not. It tries `match` and `updated` once and shows that the order differs from `trend`.
- [ ] **Step 4: Commit** `Filter the Workshop like Wallpaper Engine does`

### Task 2: The sidebar and the slim bar

**Files:** Modify `ui/index.html`, `tests/ui/{page.spec,fake-app}.js`, settings keys in `app/src/commands.rs` if needed.

- [ ] **Step 1: Failing page tests**: each group changes what is asked for; one question for several quick clicks (400 ms); Reset; the count on the button; the three states of a genre by mouse and keyboard; Best match comes and goes with the search; the time range only at Most popular; Not installed yet; nothing found with filters offers Reset; "Show adult content" from 1.4.0 is taken over; both views remember their own; My wallpapers filters and sorts without asking Steam; folded away and back; 760 wide.
- [ ] **Step 2: Build it.** The settings of all wallpapers become one bar.
- [ ] **Step 3: Pictures** at 1280x800, 1920x1080 and 760 wide in two accent colors. Look at them.
- [ ] **Step 4: Commit** `Give the Wallpapers page Wallpaper Engine's filters`

### Task 3: A wallpaper's own settings, down to the player

**Files:** Create `crates/core/src/wallpapers/look.rs`; modify `library.rs`, `choice.rs`, `players.rs`, `app/src/{wallpapers,commands}.rs`, `ui/bridge.js`, `app/capabilities/main.json`.

**Interfaces:**
- Produces: `wallpapers.look(path)` → `{own:[{key,label,kind:'switch'|'slider'|'color'|'list'|'text'|'heading',value,default,min,max,step,options:[{label,value}],shown:bool}], fileSettings: n, picture:{brightness,contrast,saturation,hue,gamma,fit,flipX,flipY,speed}, can:[...]}`; `wallpapers.setLook(path, {own:{key:value}, picture:{...}})` → the same; `wallpapers.resetLook(path, 'own'|'picture')`.
- Consumes: `Players`' restart after 400 ms of quiet, as for the volume.

- [ ] **Step 1: Find out** in the player's 3.1.0 source, for scene, video, web, preset, picture and GIF: which settings each really applies, how a color, a list and a switch have to be written, how the key of a wallpaper is made from its path, and whether giving the player an `APPDATA` of its own keeps the user's frame-rust settings out without hurting WebView2 or mpv. Put a table in the report.
- [ ] **Step 2: Failing tests** for reading (all kinds, odd ones of Review Focus 3, conditions, a preset's values), for checking values, for what is written for the player, for saving and taking over, for one restart.
- [ ] **Step 3: Build it.** The player's file is made anew before each start and holds nothing but what RGB Studio decided.
- [ ] **Step 4: Commit** `Change a wallpaper's own settings`

### Task 4: The edit panel

**Files:** Modify `ui/index.html`, `tests/ui/{page.spec,fake-app}.js`.

- [ ] **Step 1: Failing page tests**: opens from what plays and from a card; every kind of control; a setting that depends on another comes and goes; a drag sends the last value, in order; the reset of each group; labels are text; an error from the app is said; it follows when another wallpaper is started or removed; keyboard and Escape; focus back to where it came from.
- [ ] **Step 2: Build it. Step 3: Pictures** as in Task 2.
- [ ] **Step 4: Commit** `Edit a wallpaper on the page`

### Task 5: The helper that subscribes

**Files:** Create `crates/steam-helper/`, `app/src/steam.rs`; modify `app/src/{workshop,desktop_user,commands}.rs`, `ui/bridge.js`, `app/capabilities/main.json`, `tools/build.ps1`, the installer's list of files, `Cargo.toml`.

**Interfaces:**
- Helper: `rgb-steam.exe <folder of wallpaper_engine>`; lines in: `subscribe <id>`, `unsubscribe <id>`, `quit`; lines out: `ready`, `failed <word>`, `state <id> <word> [<done> <of>]`. It ends by itself when its input closes, and after 10 s without work. App 431960 through the environment, no `steam_appid.txt` on disk.
- Produces: `workshop.subscribe(id)` and `workshop.unsubscribe(id)` → `{ok, error}`; event `workshop.onProgress({id, state:'asking'|'downloading'|'done'|'gone'|'failed', done, of, why})`. "Arrived" stays the word of the library's look, as in 1.4.0.

- [ ] **Step 1: Failing tests** against a made-up helper: order, doubles, a crash in the middle, silence (60 s without a sign), Steam not running, not owned, unsubscribing what plays; and of the helper against a made-up `steam_api64.dll` built in the tests: both ways to start the API (`SteamAPI_InitFlat`, and `SteamAPI_Init` of older ones), the newest `SteamAPI_SteamUGC_v0NN` that is there, a missing function is `failed`, never a crash.
- [ ] **Step 2: Build it.** Not elevated is checked by the helper itself, too: started as admin it refuses.
- [ ] **Step 3: Commit** `Subscribe through the running Steam`

### Task 6: One click on the page

**Files:** Modify `ui/index.html`, `tests/ui/{page.spec,fake-app}.js`.

- [ ] **Step 1: Failing page tests**: click → Subscribing → percent → Play; several at once; a failure says why and opens Steam; Unsubscribe asks once and works in both views; the card of what plays; coming back to the page in the middle of a download shows it.
- [ ] **Step 2: Build it. Step 3: Commit** `Subscribe with one click`

### Task 7: Prove it on Windows

**Files:** Modify `tools/smoke-wallpaper.ps1`, `.github/workflows/windows.yml`, `README.md`, `Cargo.toml` (`1.5.0`).

- [ ] **Step 1:** in the installed app: a filter set and Best match against the real Steam; a web wallpaper whose color setting is changed on the page, seen on the screen; brightness of a video and of a picture, seen on the screen; the subscribe path with the made-up DLL in a made-up Wallpaper Engine, the helper not as admin and gone afterwards; without it, Steam is opened as before. A 1.4.0 with saved choices is updated and keeps them.
- [ ] **Step 2: README. Step 3:** the whole workflow green; `pace` as before.
- [ ] **Step 4: Commit** `Check the new Wallpapers page on Windows`
