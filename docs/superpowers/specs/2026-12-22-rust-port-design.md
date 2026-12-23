# RGB Studio in Rust, plus a Wallpapers tab - design

Date: 2026-12-22. Starting point: v1.1.1 (Electron 45, Python drivers).

## Why

Make RGB Studio lighter and simpler to install: no bundled browser, no Python
to set up on each PC. (This is our reading of the request, not a quote.) The
Wallpapers tab adds a free alternative to Wallpaper Engine in the same app.

## What was decided

- Replace Electron with Rust.
- Move the Kraken, MonsGeek and Logitech drivers from Python to Rust too.
- Then bug check the whole app.
- Then add live wallpapers, based on frame-rust, in a new tab.

## Order

Each step ends in a version that can be used and released on its own.

1. **Swap.** Same app on Rust. Python drivers still run, unchanged.
2. **Wallpapers tab.** Was last at first; moved up on 2026-12-23. Workshop
   scenes come first in it.
3. **Drivers.** Kraken, then keyboard, then mouse, one at a time.
4. **Bug check.** The whole app; fix what is found.

Each step has its own plan in `docs/superpowers/plans/`: step 1's is
`2026-12-22-rust-swap.md`, the Wallpapers tab's `2026-12-23-wallpapers-tab.md`.

## Goals

- Everything v1.1.1 does still works and looks the same.
- "Install & restart" in v1.1.1 upgrades to the Rust version with no extra
  steps, removes the Electron copy, and causes no new admin prompt.
- Settings, device looks, LED counts, profiles, mouse/keyboard backups and the
  LCD overlay layout carry over.
- Lighting, the LCD overlay and mouse-button actions keep running with the
  window closed to the tray.
- After the drivers step, no PC needs Python.

## Not goals

- No redesign of the existing pages.
- No new device support, no Linux/macOS version.
- No code signing (v1.1.1 has none either).

## What would make this a failure

- A mouse, keyboard or Kraken left in a bad state by a rewritten driver.
- An update that strands an existing install, or leaves two copies fighting
  over the same devices.
- Lost settings.

## Approaches considered

| Approach | Trade-off |
|---|---|
| **Tauri: Rust app, existing page in Windows' WebView2 (chosen)** | Keeps the UI. WebView2 comes with Windows 11 and the installer adds it if missing. The page still costs memory while it is open. |
| Fully native UI (egui, Slint) | Lightest, but about 3,000 lines of working UI get redesigned for no new feature. |
| Keep Electron, move only the drivers and effects | Leaves the biggest part of the weight in place. |

## Step 1: the swap

**Layout.** `crates/core` holds everything that is not Windows-specific
(effects, OpenRGB connection, settings, overlay drawing, updater) so it can be
tested anywhere. `app` holds the Tauri shell and Windows code. `ui` holds the
page.

**The page** talks to the app through `window.rgb` today. A small
`ui/bridge.js` provides the same functions on Tauri, so the page itself barely
changes. Windows' minimize/maximize/close buttons are drawn by the page, since
Tauri has no equivalent of Electron's title-bar overlay.

**Work moves out of the page.** Today the page starts the OpenRGB connection,
restores the LCD picture and draws the LCD overlay. The app does all three
itself, so the page can be unloaded. It is unloaded after the window has been
hidden for 10 minutes: soon enough to free memory, late enough not to throw
away edits when someone tucks the window away for a moment.

**Effects** are ported to Rust. `ui/effects.js` stays for the on-screen
previews, and a test compares both on the same inputs so they cannot drift.

**Data.** Same folder (`%APPDATA%\rgb-studio`), same files, same formats, so
going back to v1.1.1 stays possible. Files are now written to a temporary file
and renamed, so a crash cannot leave half a file. The overlay layout lives in
Electron's browser storage and is imported once into `settings.json`.

**Installing over v1.1.1.** v1.1.1 runs the new installer with
`/S --force-run`. The new installer therefore:
1. finds the Electron copy by its registry key
   (`Software\30087bc8-604d-562e-a473-3c6edd703c4b`, per-user or all-users);
2. runs its uninstaller silently with `--updated`, which keeps the
   "RGB Studio" scheduled task and user data;
3. installs, creates the shortcuts, and honours `--force-run` by starting the
   app with the installer's own admin rights. Tauri's `/R` switch is not used:
   it starts the app without admin rights, which would cause a prompt.

If the old uninstaller fails, the new version still installs and starts.

**Building.** Needs Rust and Microsoft's C++ Build Tools instead of Node. The
double-click `.bat` files keep their names and jobs, and the dev build still
lands in `dist\win-unpacked\RGB Studio.exe` so existing pins work.

**Checking on real Windows.** Development happens on Linux without the
hardware. A GitHub Actions job builds on Windows, runs the tests, and performs
the real v1.1.1 -> new version upgrade.

**Fixed along the way,** because the new structure rules them out:
- A crashed Python driver no longer looks like a lost OpenRGB connection.
- A mouse reply that arrives after its timeout is no longer taken as the answer
  to the next command.
- An OpenRGB server that accepts a connection but never answers no longer
  blocks every later scan.

## The drivers

- HID devices (keyboard, mouse, Kraken commands) use `hidapi`; the Kraken
  screen uses WinUSB, bound exactly as it is today. No new Zadig step.
- **Safety check before any hardware.** The Python driver and the Rust driver
  are run against the same simulated device, and every byte they send must
  match, for every command. Pictures and GIFs are the exception: a different
  encoder gives different bytes, so those are decoded and checked for size,
  frame count, timing and the 24 MB limit.
- Existing protections stay: checksum before writing, backup of the original,
  read-back after writing, "Restore original", Kraken upload rate limits.
  Existing backup files stay readable.
- Each driver is released and tried on the real device before the next starts.
  Its Python file is deleted only after that.

## The bug check

The whole app, Rust and page. Already known:
- Switching an OpenRGB device off freezes it on its last color, while the pump
  ring and keyboard go dark. They should behave the same.

## The Wallpapers tab

- frame-rust (GPL-3.0-only) ships its wallpaper player as a separate program.
  RGB Studio bundles a pinned, checksum-verified release of the player and
  controls it, the way it already does with OpenRGB. RGB Studio keeps its own
  license; frame-rust's license and notices ship next to the player.
- **Runs as the normal user, never as admin.** RGB Studio runs elevated and
  wallpapers can be web pages, so the player is started with the desktop
  user's rights.
- The tab: a library of added wallpapers, add file or link, a choice per
  monitor, volume/mute, pause while an app is fullscreen or maximized, and "show
  again at startup".
- Videos, GIFs, images, web pages and Live2D work on their own. Steam Workshop
  scenes need Wallpaper Engine installed; the tab says so where it matters.

## Left to the builder

Internal structure, crate choices beyond those named, log wording, and small
UI placement in the new tab within the existing style.
