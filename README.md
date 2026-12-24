# RGB Studio

Personal all-in-one RGB manager. One effects engine on one shared clock drives
every device in sync: OpenRGB devices (motherboard headers, RAM, GPU, NZXT
controllers, Corsair, ...), plus native drivers for an NZXT Kraken Elite V2
(pump ring + LCD) and a MonsGeek M1 V5 HE keyboard.

Also: mouse settings saved on the mouse (Logitech HID++: DPI, polling, buttons,
macros, G HUB-style actions) and keyboard settings saved on the keyboard
(MonsGeek HE: actuation, Rapid Trigger, remaps, macros) on the Peripherals page.
And moving wallpapers on the Wallpapers page: find them in Steam's Workshop, or use
your own files.

Windows only. Built for one person's PC - it works on others, but expect rough
edges with hardware it hasn't seen.

## Building from a fresh clone

Needs:

- **Rust** 1.92 or newer: `winget install --id Rustlang.Rustup -e`
- Microsoft's **C++ Build Tools**, with "Desktop development with C++". If they
  are missing, the build says so and shows the command that installs them.
- **Python 3** - the Kraken, keyboard and mouse drivers are small Python scripts:
  `py -m pip install hidapi pyusb libusb-package pillow`
- The **WebView2 Runtime**, which shows the window. Windows 11 has it; the
  installer gets it from Microsoft on PCs that don't.

1. Clone, then double-click **Build RGB Studio.bat**. The first run takes some
   minutes and downloads the OpenRGB backend into `bin\OpenRGB` and the wallpaper
   player into `bin\frame-rust` - they aren't stored in this repo.
2. Optional: `tools\update-lhm.ps1` downloads LibreHardwareMonitor for CPU/GPU
   temperatures on the Kraken LCD overlay.
3. Optional: GIF search on the Kraken LCD needs a free GIPHY API key
   (developers.giphy.com) - paste it in Settings, or put
   `{ "giphyKey": "..." }` in `app\local-config.json` (git-ignored). A key in the
   old place, `src\local-config.json`, is moved there by the build.

## Everyday use

| Double-click | What it does |
|---|---|
| **Build RGB Studio.bat** | After code changes: stops the app, rebuilds (~1 min), starts it. |
| **Build Installer.bat** | Makes `dist\RGB-Studio-Setup.exe` for another PC. The first run also installs the Tauri command line tool (some minutes). |
| **Collect Diagnostics.bat** | Writes a report + logs to `diagnostics\` for debugging. |

The app is **`dist\win-unpacked\RGB Studio.exe`** - pin that to the taskbar /
Start. It handles admin rights itself:

- First run asks for admin once (UAC), then registers a "RGB Studio" scheduled
  task pointed at itself. Every later launch goes through that task: admin,
  no prompt.
- Starts with Windows (hidden in the tray). Toggle with the tray icon >
  **Start with Windows**.
- Opening it while it's already running just brings the window up.

## Wallpapers

**My wallpapers** lists what you have subscribed to in Steam's Workshop for
Wallpaper Engine, in all your Steam libraries. Click one to put it on the
desktop, behind the icons; with more than one monitor, choose first whether it is
for all or for one of them. **Stop** takes it away again.

- **Scenes** need Wallpaper Engine installed through Steam: they use its files. It
  doesn't have to run. If it does, both draw on the desktop, so quit it.
- **Videos** and **web pages** from the Workshop play without it. Programs
  ("application" wallpapers) are never started.
- **Add file** adds videos, pictures, web pages and Live2D models of your own.
  They stay where they are; the page only remembers them.
- New subscriptions are in the list when you come back to the page, once Steam has
  downloaded them. It looks at most once a minute; **Rescan** looks at once.
- **Edit** changes how a wallpaper looks: what its maker lets you set, such as its
  colors, and brightness, contrast, fit and more. It is kept for each wallpaper, and
  **Reset to default** takes it back.
- **Filters** beside the list show only some of them: by type, age rating or genre.
- **Unsubscribe** asks first. Then Steam deletes the wallpaper from this PC.
- Videos are silent until you switch Mute off. With the same wallpaper on several
  monitors, only one plays the sound: the main monitor, if it shows it.
- Wallpapers pause while an app is fullscreen or maximized on their monitor, while
  Windows is locked, and in battery saver. They are shown again when RGB Studio
  starts. Both can be switched off.
- **Free graphics memory while paused** is for games that need all of it. Scenes only,
  and they take a moment to come back.
- They go on when you close the window to the tray, and end when you quit
  RGB Studio.

**Browse Workshop** is where you find new ones. Scroll through what is popular, or
search; a Workshop link or number works too. The filters are Steam's own, with
category and resolution as well, and a search is sorted by the best match.

1. Click a wallpaper that says **Subscribe**. Your running Steam subscribes to it and
   downloads it; its picture shows how far that is.
2. Click it again once it says **Play**. It is in My wallpapers from then on.

- Subscribing with one click needs Wallpaper Engine, and Steam has to be running. If it
  can't be done, Steam opens and shows the wallpaper: press **Subscribe** there.
  RGB Studio waits for it for 15 minutes, and never asks for your Steam account.
- While Steam downloads one, your friends there may see you playing Wallpaper Engine.
- A **preset** is made of another wallpaper. If you don't have that one, the preset's
  card leads you to it.
- Under **Age rating** only Everyone is chosen at first. Even with all of them, Steam
  leaves some adult wallpapers out, as RGB Studio isn't signed in.
- It shows at most 1000 wallpapers at a time. Search to find the others.
- The list comes from Steam's public web page. If Steam changes that page, RGB Studio may
  not be able to read it any more. Then it says so and offers **Open the Workshop in
  Steam** instead, until an update of RGB Studio fixes it. My wallpapers and what plays
  don't depend on it.

If one says **Failed**, the reason is beside it; **Try again** starts it anew. If
you sign in with one account and approve RGB Studio with another (an
administrator's), wallpapers play, but the page can't tell the player's own reason.

The player is a program of its own, frame-rust, and runs without admin rights. The
build downloads one certain release of it and checks its SHA-256;
`tools\update-wallpaper-player.ps1` has both.

## Updates (GitHub Releases)

| Double-click | What it does |
|---|---|
| **Publish Update.bat** | Builds a new version and publishes it as a GitHub release. |

Every installed RGB Studio checks the repo's latest release (a minute after
start, then every 6 hours; Settings > Updates > Check now) and shows
**Install & restart**. The installer is downloaded from GitHub only, checked
against the release's SHA-256 file, run silently, and the new version starts
by itself. Nothing installs without a click.

An update goes into the folder the app is already in and replaces what is there,
version 1.1.1 included. Settings and shortcuts stay. What the installer
did is in `%APPDATA%\rgb-studio\install.log`.

Publishing needs a GitHub fine-grained token (this repo only, Contents: read
and write). The script opens the GitHub page the first time and stores the
token encrypted for your Windows user (`%APPDATA%\rgb-studio\github-publish-key.txt`,
DPAPI) - it never goes in the repo. Push your code in GitHub Desktop first;
afterwards commit the version bump in `Cargo.toml` and `Cargo.lock`.

Updates install the regular (installed) copy. The dev build in
`dist\win-unpacked` doesn't update itself - install a published version once
(the script offers to) and use that day to day.

## Other PCs

Run **Build Installer.bat**, copy `dist\RGB-Studio-Setup.exe` over, run it.
RAM / motherboard lighting needs the free PawnIO driver (https://pawnio.eu);
the app shows a banner with a download button if it's missing. Kraken and
MonsGeek support only switch on when that hardware is plugged in.

## Layout

```
app\                   the app: window, tray, admin hand-off, updates, drivers
app\installer\         what the installer does besides copying files
crates\core\           effects engine, OpenRGB connection, settings, LCD pictures
crates\steam-helper\   subscribes through the running Steam (runs without admin rights)
ui\                    the page in the window
tests\ui\              tests of the page
tests\driver\          tests of the mouse driver, with simulated mice
bin\OpenRGB\           OpenRGB backend (bundled, runs hidden)
bin\frame-rust\        the wallpaper player (bundled, runs without admin rights)
bin\sensors.ps1 + LHM  CPU/GPU temps for the LCD overlay
kraken\                Python drivers: Kraken ring/LCD, MonsGeek keyboard
peripherals\           Python driver: Logitech mouse DPI/polling/buttons/macros
tools\                 build.ps1, diagnose.ps1, update-openrgb.ps1, update-lhm.ps1,
                       update-wallpaper-player.ps1
_archive\              old scripts/backups, no longer used (safe to delete)
```

## Tests

```
cargo test --workspace --locked
node --test tests/ui/bridge.test.js
node --test tests/ui/page.spec.js
python3 -m unittest discover -s tests/driver
```

The two `node` ones need Node.js, and `page.spec.js` needs Playwright with Chromium as
well. `tools/test-installer.sh` tries the installer under Wine on Linux: updates
from 1.1.1 in each kind of folder, first installs, and uninstalling.
`.github\workflows\windows.yml` does it on a real Windows at GitHub, with a look
into the running app and with wallpapers that really play; the page of each run
has the installer it made.

## Notes

- Only one program can own a device: close iCUE, Armoury Crate, MSI Center,
  SignalRGB, NZXT CAM.
- Updating OpenRGB: quit the app, run
  `powershell -ExecutionPolicy Bypass -File tools\update-openrgb.ps1`, then
  Build RGB Studio.bat.
- Kraken: both USB interfaces bound to WinUSB (Zadig). The sensor overlay uses
  bucketless Q565 streaming; repeated bucket uploads can wedge the cooler into
  its bootloader (1e71:3011) - only a PSU power-off recovers that.
- Settings page: theme/accent, Start with Windows, RAM refresh (default 30 fps),
  Kraken pump ring mode (Synced = streamed per LED on the shared clock; Firmware
  = the cooler's own animations, smooth but not in sync) and ring refresh rate.
- Kraken ring: streamed with the cooler's live-frame command (`26 14`, one
  512-byte report per frame, paced by its ~2 ms acknowledgement) - documented
  from an NZXT CAM capture by ushineko/sanshoku (docs/kraken-lighting.md). The
  older `22`/`2A` per-LED commands are acknowledged only after ~0.4 s, which
  capped streaming at ~2 updates/s. "Cooler's own" mode uses the firmware
  effects (`2A 04`) with your colors and speed instead. OpenRGB's Kraken
  detector is switched off so it can't fight over the ring.
- LED counts: OpenRGB reports them for every device that can; plain ARGB
  headers can't (one-way data line), so those are set once under a device's
  LED setup and remembered. Direct mode is re-applied after sleep/unlock and
  whenever a card drops out of it (checked every 2 minutes, no blinking).
- Peripherals (Logitech HID++ mice): DPI speeds, polling rate, button
  assignments and macros are written to the mouse's onboard profile (feature
  0x8100), so they work with nothing running. Close G HUB first. Every save
  checks the profile CRC, backs up the original sector
  (`%APPDATA%\rgb-studio\peripheral-backups`), verifies by reading back, and
  "Restore original" puts it back. Macros live in a separate sector that's
  blank, already this profile's, or tagged `RGBS` (ours) - never another
  profile's. Macro names are kept in RGB Studio's settings (the mouse only
  stores the key sequence).
- The PRO X SUPERLIGHT 2c (onboard profile format 7) also has separate DPI for
  left-right and up-down, the polling rate for wireless and for the cable, and
  its battery level there. It is one mouse to RGB Studio by cable and by
  receiver, with one backup (`logi-u<hash>-sector1.bin`). Lift-off distance
  isn't offered until it is certain which stored value means what. G HUB's bunny
  hopping and click settings stay as they are.
- Button actions: Windows shortcuts, media keys, ClipVault (its hotkeys are
  read from `%APPDATA%\ClipVault\settings.json`), Discord/OBS (the button
  presses Ctrl+F13-F19; link it once in their keybind settings) are all plain
  key presses stored on the mouse. "Apps & sites" buttons press Ctrl+Alt+F13-F24
  (then Ctrl+Shift+Alt), which RGB Studio catches as a global hotkey and opens
  through explorer.exe so the app runs as you, not as admin.
- MonsGeek M1 V5 HE (Peripherals page, wired): actuation / release points,
  Rapid Trigger (per key), dead zones, polling rate, key remaps (same action
  list as the mouse: Windows shortcuts, ClipVault, Discord/OBS, apps, media,
  macros) - all stored on the keyboard's active profile. Handled inside
  `kraken\monsgeek_he.py` (it already owns the keyboard for lighting), using the
  wire format documented by echtzeit-solutions/monsgeek-akko-linux. The first
  read saves the original tables + keymap to
  `%APPDATA%\rgb-studio\peripheral-backups\monsgeek-<id>-p<profile>-original.json`
  for "Restore original"; RGB Studio's keyboard macros use slots 15 and down
  (the MonsGeek app fills from 0). The Fn key is never remapped.
- Logs: `%APPDATA%\rgb-studio\app.log`, `kraken\driver.log`, `kraken\monsgeek.log`,
  `peripherals\peripherals.log`; the installer: `%APPDATA%\rgb-studio\install.log`; the wallpaper player:
  `%APPDATA%\rgb-studio\wallpaper-<monitor>.log` and `wallpaper-<monitor>-2.log`,
  which take turns when a wallpaper starts while the one before it still plays.

## Security notes

RGB Studio runs with admin rights (OpenRGB needs them for RAM/motherboard
SMBus access), so it is careful about what it starts:

- Driver scripts only come from the app's own folder (or the project folder
  for a dev build) - never from folders other programs can create.
- OpenRGB's SDK server is for this PC only: a Windows Firewall rule blocks
  network access to OpenRGB.exe (localhost is unaffected).
- The UI is a single local page, built into the exe, with a content security
  policy; it can't navigate away or open windows, only talks to GIPHY, loads the
  Workshop's pictures from Steam, and can only call the app's own commands.
- Steam is asked for the Workshop's list only once you open Browse Workshop, by the app
  itself, without an account. What is in that list is written by strangers, so it is
  only ever shown as text and pictures.
- Steam is opened as your normal user, never as admin, and only with an address that
  RGB Studio makes itself: the Workshop's, or a wallpaper's by its number.
- What subscribes through the running Steam is a small program of its own. It runs as
  your normal user too, only when you click, and ends once that is done.
- Mouse/keyboard "open app or website" actions only run targets you saved,
  and they start through Explorer as your normal user, not as admin.
- Wallpapers are made by strangers, so their player runs as your normal user, never
  as admin: with what Explorer may do, and not at all if that can't be had.
- Updates are verified against the published SHA-256 before running.
- Known limit: the Python drivers run with the app's rights. Install Python
  "for all users" (Program Files) so ordinary programs can't modify it.

## License

RGB Studio is free software under the **GNU GPL v3.0 or later** (see `LICENSE`).
Parts of `kraken\nzxt_kraken.py` are ported from liquidctl (GPL-3.0), which is
one reason for this choice.

## Credits

RGB Studio stands on other people's reverse-engineering work. Thank you to:

- **OpenRGB** (GPL-2.0, https://gitlab.com/CalcProgrammer1/OpenRGB) - the
  backend that talks to most devices. Not included here: the build downloads
  the official release, and its source is at the link.
- **frame-rust** by aliumutidiz (GPL-3.0-only) - plays the wallpapers, as a program
  of its own. Not in this repo: the build puts its release v3.1.0 into the app,
  and the source of that is at
  https://github.com/aliumutidiz/frame-rust/tree/v3.1.0. Its license
  and those of what it contains (`THIRD_PARTY_NOTICES.txt`) are beside it in the
  installed app, in `resources\bin\frame-rust`.
- **mpv** (https://github.com/mpv-player/mpv) and **FFmpeg**
  (https://ffmpeg.org) - play the videos, as the `libmpv-2.dll` that comes with
  frame-rust. LGPL-2.1 or later: built without the GPL parts by
  https://github.com/zhongfly/mpv-winbuild, which has the build scripts.
- **openrgb-sdk** by Mola19 (MIT, Copyright (c) 2021 Mola19) - the OpenRGB
  connection reads and writes packets the way it does. Its license is in
  `crates\core\src\openrgb\LICENSE-openrgb-sdk`, and beside the installed app.
- **liquidctl** (GPL-3.0, https://github.com/liquidctl/liquidctl) - Kraken
  bucket/LCD transfer and lighting protocol.
- **cypherxdev77/nzxt-cam-linux** (MIT) - Kraken Elite 2024 LCD protocol.
- **LeProta/NZXTKrakenLCDPlugin** (MIT) - bucketless Q565 streaming and the
  shared-HID setup.
- **ushineko/sanshoku** - the Kraken live ring frame command (`26 14`) and
  firmware effects, documented from an NZXT CAM capture.
- **echtzeit-solutions/monsgeek-akko-linux** (GPL-3.0) - the MonsGeek / Akko
  HE keyboard protocol (screen sync, actuation, Rapid Trigger, key matrix,
  macros) and its firmware safety limits.
- **libratbag**, **Solaar** and **lowtech** - Logitech HID++ 2.0 onboard
  profile, button and macro formats.
- **LibreHardwareMonitor** (MPL-2.0) - optional CPU/GPU temperatures; downloaded,
  not included.
- **PawnIO** (https://pawnio.eu) - the SMBus driver RAM/motherboard lighting needs.
- **GIPHY** - GIF search.
- **Tauri** (MIT or Apache-2.0) - the app shell and the installer, which is made
  with **NSIS** (zlib license).
- **Microsoft Edge WebView2** - shows the window. Part of Windows, under
  Microsoft's own terms; the installer contains Microsoft's small setup for it.
- **tiny-skia** (BSD-3-Clause) and **ab_glyph** (Apache-2.0) - draw the overlay on
  the Kraken's LCD.

Not affiliated with NZXT, Logitech, MonsGeek, Razer or any other hardware
maker, nor with Valve or Wallpaper Engine; product names are theirs.
