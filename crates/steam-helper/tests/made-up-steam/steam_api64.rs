//! A made-up `steam_api64.dll` for the tests, which build it themselves. It has the
//! functions of Valve's that the helper uses, and only plays that there is a Steam.
//! It is never a part of RGB Studio.
//!
//! The words in `does.txt`, in the folder that the program was given, decide how it
//! behaves:
//!   closed    Steam doesn't run
//!   refuses   Steam doesn't want this program
//!   ignores   nothing that it is asked for happens
//!   crashes   the program ends when it subscribes
//!   ends      Steam ends when it is asked for something
//! What it is asked for is written to `calls.txt` there.
//!
//! With `--cfg older` it is one of long ago, and with `--cfg lacking` a function is
//! missing.

use std::collections::HashMap;
use std::ffi::c_char;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Looks at its state until an item is there.
const LOOKS: u32 = 8;
const SIZE: u64 = 4_000_000_000;

#[derive(Clone, Copy)]
struct Item {
    subscribed: bool,
    looks: u32,
}

#[derive(Default)]
struct Steam {
    items: Option<HashMap<u64, Item>>,
    has_ended: bool,
}

static STEAM: Mutex<Steam> = Mutex::new(Steam {
    items: None,
    has_ended: false,
});

fn steam() -> MutexGuard<'static, Steam> {
    STEAM.lock().unwrap_or_else(PoisonError::into_inner)
}

fn folder() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::args_os().nth(1)?);
    folder.is_absolute().then_some(folder)
}

fn does(word: &str) -> bool {
    let words = folder().and_then(|folder| fs::read_to_string(folder.join("does.txt")).ok());
    words.is_some_and(|words| words.split_whitespace().any(|w| w == word))
}

fn note(call: &str) {
    let Some(folder) = folder() else { return };
    let calls = folder.join("calls.txt");
    let calls = OpenOptions::new().create(true).append(true).open(calls);
    if let Ok(mut calls) = calls {
        let _ = writeln!(calls, "{call}");
    }
}

fn init(call: &str) -> i32 {
    let id = |name| std::env::var(name).unwrap_or_default();
    note(&format!(
        "{call} {} {}",
        id("SteamAppId"),
        id("SteamGameId")
    ));
    match () {
        _ if does("closed") => 2,
        _ if does("refuses") => 1,
        _ => 0,
    }
}

#[cfg(not(older))]
#[no_mangle]
pub extern "C" fn SteamAPI_InitFlat(reason: *mut c_char) -> i32 {
    if !reason.is_null() {
        unsafe { reason.write_bytes(0, 1024) };
    }
    init("InitFlat")
}

#[no_mangle]
pub extern "C" fn SteamAPI_Init() -> bool {
    init("Init") == 0
}

#[no_mangle]
pub extern "C" fn SteamAPI_Shutdown() {
    note("Shutdown");
}

#[no_mangle]
pub extern "C" fn SteamAPI_IsSteamRunning() -> bool {
    !does("closed") && !steam().has_ended
}

#[no_mangle]
pub extern "C" fn SteamAPI_RunCallbacks() {}

#[no_mangle]
pub extern "C" fn SteamAPI_SteamUGC_v014() -> usize {
    14
}

#[cfg(not(older))]
#[no_mangle]
pub extern "C" fn SteamAPI_SteamUGC_v021() -> usize {
    21
}

fn ask(call: &str, ugc: usize, id: u64, subscribed: bool) -> u64 {
    note(&format!("{call} v{ugc:03} {id}"));
    if does("crashes") {
        std::process::exit(3);
    }
    let ends = does("ends");
    let mut steam = steam();
    steam.has_ended = ends;
    if !does("ignores") {
        let item = Item {
            subscribed,
            looks: 0,
        };
        steam.items.get_or_insert_default().insert(id, item);
    }
    1
}

#[no_mangle]
pub extern "C" fn SteamAPI_ISteamUGC_SubscribeItem(ugc: usize, id: u64) -> u64 {
    ask("SubscribeItem", ugc, id, true)
}

#[no_mangle]
pub extern "C" fn SteamAPI_ISteamUGC_UnsubscribeItem(ugc: usize, id: u64) -> u64 {
    ask("UnsubscribeItem", ugc, id, false)
}

#[cfg(not(lacking))]
#[no_mangle]
pub extern "C" fn SteamAPI_ISteamUGC_GetItemState(_: usize, id: u64) -> u32 {
    let mut steam = steam();
    if steam.has_ended {
        return 0;
    }
    let item = steam.items.get_or_insert_default().get_mut(&id);
    match item {
        Some(item) if item.subscribed => {
            item.looks += 1;
            match item.looks {
                LOOKS.. => 1 | 4, // subscribed to, installed
                _ => 1 | 8 | 16,  // needs an update, is being downloaded
            }
        }
        _ => 0,
    }
}

#[no_mangle]
pub extern "C" fn SteamAPI_ISteamUGC_GetItemDownloadInfo(
    _: usize,
    id: u64,
    done: *mut u64,
    of: *mut u64,
) -> bool {
    let steam = steam();
    let item = steam.items.as_ref().and_then(|items| items.get(&id));
    let Some(item) = item.filter(|item| item.subscribed && item.looks < LOOKS) else {
        return false;
    };
    unsafe {
        *done = SIZE / u64::from(LOOKS) * u64::from(item.looks);
        *of = SIZE;
    }
    true
}
