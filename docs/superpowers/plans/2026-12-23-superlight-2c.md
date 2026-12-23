# PRO X SUPERLIGHT 2c Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Everything the page offers for Logitech mice, for one with profile format 7.

**Architecture:** The Python driver gets a layout per profile format and stays one file. Its tests talk to a simulated mouse through a stand-in for `hid`. The page gets what is new only when the driver reports it.

**Tech Stack:** Python 3 (`unittest`), Rust, plain JavaScript, Playwright. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-23-superlight-2c-design.md`

## Global Constraints

- Older mice: the same ids, backup names, requests and written bytes as before.
- Bytes the user didn't change stay the same. Sector 0 is never written.
- Formats other than 1 to 5 and 7 are refused, and so is a wrong checksum.
- The unit id is never printed, logged or stored, only its hash.
- No code from Solaar or libratbag.
- Not touched: `.github/workflows`, the wallpapers, the version.

## Review Focus

1. The mouse falls asleep between two chunks of a sector: the settings can be saved again or restored.
2. The cable is pulled between scan and save: the same id finds the mouse by the receiver.
3. An older mouse on the same kind of receiver has a backup: it is never written to the new one.
4. A speed in the middle is removed: the others keep their Y and lift-off.
5. A failed save isn't hidden behind a live DPI.

### Task 1: Reading

**Files:** `peripherals/logi_hidpp.py`, `tools/mouse_probe.py`; create `tests/driver/sim_mouse.py`, `tests/driver/test_logi.py`.

**Produces:** in `describe()` for format 7, besides what there is: `id: "u<hash>"`, `dpi` and `dpiY`: `{min, max, step, parts: [[from, to, step]]}`, `rates` (cable), `wirelessRates`, `live: false`, `liftNames: [[value, name]]`, `battery: {percent, charging, full}`, `profile: {speeds: [{x, y, lift}], dpis, defaultIndex, shiftIndex, wirelessHz, cableHz}`; `restorable: true` when the checksum is wrong. Command `{"cmd": "battery", "id"}` answers `{"ok": true, "battery": …}`.

- [ ] Simulated mouse with the bytes that were read; one of format 5; by cable on all indexes, by receiver.
- [ ] Tests: one card by cable, by receiver, by both; the same id; the values above; formats 6 and 8 and a wrong checksum refused; an older mouse as before; the battery command only reads.
- [ ] Code, tests, review, commit.

### Task 2: Saving

**Files:** the same.

**Consumes:** for format 7 `save` takes `speeds: [{x, y, lift}]`, `defaultIndex`, `shiftIndex`, `wirelessHz`, `cableHz`, `buttons`; what is missing stays.

- [ ] Tests: each setting changes its own bytes and the checksum only; rounding; limits; a lift-off value without a name refused; macros, and sectors that belong to others; the backup by one connection restored by the other; a failed write, sleep for a while and for good, then saving again; older mice byte for byte.
- [ ] Code, tests, review, commit.

### Task 3: The page

**Files:** `ui/index.html` (Peripherals), `ui/bridge.js`, `app/src/commands.rs`, `tests/ui/*`, `README.md`.

**Produces:** `periph_mouse_battery { id }`, `window.rgb.periph.battery(id)`.

- [ ] Tests: what is sent on a save; X and Y apart; both rates; lift-off with and without names; removing a speed; the battery, renewed without a redraw; an error stays an error; a mouse with a wrong checksum offers its restore; the older mouse as before.
- [ ] Code, tests, pictures at 1280x800 and 760, review, commit.
