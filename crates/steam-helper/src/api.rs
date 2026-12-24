//! Valve's `steam_api64.dll`, by the functions that it has for other languages
//! than C++. The one that comes with Wallpaper Engine may be of any age, so each
//! function is looked up by its name, and without one of them nothing is done.

use crate::work::Steam;
use rgb_steam_lines::Trouble;
use std::ffi::{c_char, c_void};
use std::ptr::NonNull;

/// A loaded library.
pub trait Library {
    fn find(&self, name: &str) -> Option<NonNull<c_void>>;
}

/// Steam's `ISteamUGC`. Only Steam looks into it.
type Ugc = *mut c_void;

/// C's `bool`. Only its byte counts, and from others it could be any number.
type Bool = u8;

/// Newest first. So far there were none after 021, and none of this kind before 014.
const VERSIONS: std::ops::RangeInclusive<u32> = 1..=99;

/// Room for the reason that Steam gives in words, which takes 1024. Nobody reads it.
const REASON: usize = 4096;

/// What `SteamAPI_InitFlat` answers.
const OK: i32 = 0;
const NO_STEAM_CLIENT: i32 = 2;
const VERSION_MISMATCH: i32 = 3;

enum Start {
    /// `SteamAPI_InitFlat`: says what is wrong.
    Flat(unsafe extern "C" fn(*mut c_char) -> i32),
    /// `SteamAPI_Init`, of older ones: only whether it has worked.
    Older(unsafe extern "C" fn() -> Bool),
}

/// The running Steam. Until this is dropped, Steam may show that Wallpaper Engine
/// is being played.
pub struct Api {
    ugc: Ugc,
    functions: Functions,
}

#[derive(Clone, Copy)]
struct Functions {
    is_running: unsafe extern "C" fn() -> Bool,
    run_callbacks: unsafe extern "C" fn(),
    shutdown: unsafe extern "C" fn(),
    subscribe: unsafe extern "C" fn(Ugc, u64) -> u64,
    unsubscribe: unsafe extern "C" fn(Ugc, u64) -> u64,
    state: unsafe extern "C" fn(Ugc, u64) -> u32,
    download: unsafe extern "C" fn(Ugc, u64, *mut u64, *mut u64) -> Bool,
}

/// # Safety
/// If the library has a function of that name, it must be an `F`.
unsafe fn function<F: Copy>(library: &dyn Library, name: &str) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<NonNull<c_void>>()) };
    let found = library.find(name)?;
    Some(std::mem::transmute_copy(&found))
}

impl Api {
    /// Connects to Steam, once there is all that this needs.
    ///
    /// # Safety
    /// The library must be Valve's, or have functions of the same kinds, and stay
    /// loaded.
    pub unsafe fn start(library: &dyn Library) -> Result<Api, Trouble> {
        let unfit = Trouble::Unfit;
        let functions = Functions {
            is_running: function(library, "SteamAPI_IsSteamRunning").ok_or(unfit)?,
            run_callbacks: function(library, "SteamAPI_RunCallbacks").ok_or(unfit)?,
            shutdown: function(library, "SteamAPI_Shutdown").ok_or(unfit)?,
            subscribe: function(library, "SteamAPI_ISteamUGC_SubscribeItem").ok_or(unfit)?,
            unsubscribe: function(library, "SteamAPI_ISteamUGC_UnsubscribeItem").ok_or(unfit)?,
            state: function(library, "SteamAPI_ISteamUGC_GetItemState").ok_or(unfit)?,
            download: function(library, "SteamAPI_ISteamUGC_GetItemDownloadInfo").ok_or(unfit)?,
        };
        // The functions above are those of the newest one that the library has.
        let mut names = VERSIONS.rev().map(|n| format!("SteamAPI_SteamUGC_v{n:03}"));
        let ugc = names.find_map(|name| function(library, &name));
        let ugc: unsafe extern "C" fn() -> Ugc = ugc.ok_or(unfit)?;
        let start = match function(library, "SteamAPI_InitFlat") {
            Some(flat) => Start::Flat(flat),
            None => Start::Older(function(library, "SteamAPI_Init").ok_or(unfit)?),
        };

        let answer = match start {
            Start::Flat(start) => {
                let mut reason: [c_char; REASON] = [0; REASON];
                start(reason.as_mut_ptr())
            }
            Start::Older(start) => i32::from(start() == 0),
        };
        match answer {
            OK => {}
            NO_STEAM_CLIENT => return Err(Trouble::Closed),
            VERSION_MISMATCH => return Err(unfit),
            // This also stands for a Steam that has just ended.
            _ if (functions.is_running)() == 0 => return Err(Trouble::Closed),
            _ => return Err(Trouble::Refused),
        }
        // From here on it is shut down on every way out.
        let mut api = Api {
            ugc: std::ptr::null_mut(),
            functions,
        };
        api.ugc = ugc();
        if api.ugc.is_null() {
            return Err(Trouble::Refused);
        }
        Ok(api)
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        // SAFETY: as `start` was told.
        unsafe { (self.functions.shutdown)() };
    }
}

// SAFETY, for all of them: as `start` was told, and the interface is Steam's until
// it is shut down.
impl Steam for Api {
    fn is_running(&self) -> bool {
        unsafe { (self.functions.is_running)() != 0 }
    }

    fn breathe(&self) {
        unsafe { (self.functions.run_callbacks)() }
    }

    fn subscribe(&self, id: u64) {
        // What it gives is a number to ask for the answer with. The item's state
        // tells more.
        unsafe { (self.functions.subscribe)(self.ugc, id) };
    }

    fn unsubscribe(&self, id: u64) {
        unsafe { (self.functions.unsubscribe)(self.ugc, id) };
    }

    fn state(&self, id: u64) -> u32 {
        unsafe { (self.functions.state)(self.ugc, id) }
    }

    fn download(&self, id: u64) -> Option<(u64, u64)> {
        let (mut done, mut of) = (0, 0);
        let known = unsafe { (self.functions.download)(self.ugc, id, &mut done, &mut of) };
        (known != 0).then_some((done, of))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A made-up library. What its functions do and have been asked is kept for
    /// each thread, so for each test.
    #[derive(Default)]
    struct MadeUp {
        said: Vec<String>,
        init: i32,
        runs: Bool,
        no_ugc: bool,
    }

    thread_local! {
        static STEAM: RefCell<MadeUp> = RefCell::default();
    }

    fn with<T>(what: impl FnOnce(&mut MadeUp) -> T) -> T {
        STEAM.with_borrow_mut(what)
    }

    fn say(text: String) {
        with(|steam| steam.said.push(text));
    }

    fn said() -> Vec<String> {
        with(|steam| std::mem::take(&mut steam.said))
    }

    extern "C" fn init_flat(reason: *mut c_char) -> i32 {
        // SAFETY: that is how much Valve's writes there.
        unsafe { reason.write_bytes(b'x' as _, 1024) };
        say("InitFlat".into());
        with(|steam| steam.init)
    }
    extern "C" fn init() -> Bool {
        say("Init".into());
        // Any number but 0 is a yes.
        with(|steam| if steam.init == 0 { 2 } else { 0 })
    }
    extern "C" fn shutdown() {
        say("Shutdown".into());
    }
    extern "C" fn is_running() -> Bool {
        with(|steam| steam.runs)
    }
    extern "C" fn run_callbacks() {
        say("RunCallbacks".into());
    }
    extern "C" fn ugc_14() -> Ugc {
        say("v014".into());
        ugc(14)
    }
    extern "C" fn ugc_21() -> Ugc {
        say("v021".into());
        ugc(21)
    }
    fn ugc(version: usize) -> Ugc {
        match with(|steam| steam.no_ugc) {
            true => std::ptr::null_mut(),
            false => version as Ugc,
        }
    }
    extern "C" fn subscribe(ugc: Ugc, id: u64) -> u64 {
        say(format!("{} subscribe {id}", ugc as usize));
        1
    }
    extern "C" fn unsubscribe(ugc: Ugc, id: u64) -> u64 {
        say(format!("{} unsubscribe {id}", ugc as usize));
        1
    }
    extern "C" fn state(ugc: Ugc, id: u64) -> u32 {
        ugc as u32 * 1000 + id as u32
    }
    extern "C" fn download(_: Ugc, id: u64, done: *mut u64, of: *mut u64) -> Bool {
        if id != 5 {
            return 0;
        }
        // SAFETY: both are the caller's.
        unsafe {
            *done = 1 << 33;
            *of = 1 << 34;
        }
        0x80
    }

    type Table = HashMap<&'static str, *const c_void>;

    impl Library for Table {
        fn find(&self, name: &str) -> Option<NonNull<c_void>> {
            NonNull::new(self.get(name)?.cast_mut())
        }
    }

    /// A library of today, which has both ways to start.
    fn newest() -> Table {
        with(|steam| {
            *steam = MadeUp {
                runs: 1,
                ..Default::default()
            }
        });
        HashMap::from([
            ("SteamAPI_InitFlat", init_flat as *const c_void),
            ("SteamAPI_Init", init as _),
            ("SteamAPI_Shutdown", shutdown as _),
            ("SteamAPI_IsSteamRunning", is_running as _),
            ("SteamAPI_RunCallbacks", run_callbacks as _),
            ("SteamAPI_SteamUGC_v014", ugc_14 as _),
            ("SteamAPI_SteamUGC_v021", ugc_21 as _),
            ("SteamAPI_ISteamUGC_SubscribeItem", subscribe as _),
            ("SteamAPI_ISteamUGC_UnsubscribeItem", unsubscribe as _),
            ("SteamAPI_ISteamUGC_GetItemState", state as _),
            ("SteamAPI_ISteamUGC_GetItemDownloadInfo", download as _),
        ])
    }

    fn start(library: &Table) -> Result<Api, Trouble> {
        // SAFETY: the functions are of the right kinds.
        unsafe { Api::start(library) }
    }

    fn trouble(library: &Table) -> Trouble {
        start(library).err().expect("it has started")
    }

    #[test]
    fn steam_is_asked_by_the_newest_functions_there_are() {
        let api = start(&newest()).unwrap();
        assert_eq!(said(), ["InitFlat", "v021"]);
        api.breathe();
        api.subscribe(u64::MAX);
        api.unsubscribe(7);
        let asked = [
            "RunCallbacks",
            "21 subscribe 18446744073709551615",
            "21 unsubscribe 7",
        ];
        assert_eq!(said(), asked);
        assert_eq!(api.state(5), 21_005);
        assert_eq!(api.download(5), Some((1 << 33, 1 << 34)));
        assert_eq!(api.download(6), None);
        assert!(api.is_running());
        with(|steam| steam.runs = 0);
        assert!(!api.is_running());
        drop(api);
        assert_eq!(said(), ["Shutdown"]);
    }

    #[test]
    fn an_older_library_starts_the_older_way() {
        let mut library = newest();
        library.remove("SteamAPI_InitFlat");
        library.remove("SteamAPI_SteamUGC_v021");
        let api = start(&library).unwrap();
        assert_eq!(said(), ["Init", "v014"]);
        assert_eq!(api.state(5), 14_005);
    }

    #[test]
    fn without_one_of_the_functions_nothing_is_begun() {
        let all = newest();
        for name in all.keys() {
            let mut library = newest();
            library.remove(name);
            if matches!(*name, "SteamAPI_InitFlat" | "SteamAPI_SteamUGC_v021") {
                library.remove("SteamAPI_Init");
                library.remove("SteamAPI_SteamUGC_v014");
            } else if matches!(*name, "SteamAPI_Init" | "SteamAPI_SteamUGC_v014") {
                continue; // there are newer ones
            }
            assert_eq!(trouble(&library), Trouble::Unfit, "{name}");
            assert_eq!(said(), [""; 0], "{name}");
        }
        assert_eq!(trouble(&Table::new()), Trouble::Unfit);
    }

    #[test]
    fn a_steam_that_doesnt_want_to_says_why() {
        for (answer, runs, expected) in [
            (1, 1, Trouble::Refused),
            (1, 0, Trouble::Closed),
            (2, 1, Trouble::Closed),
            (3, 1, Trouble::Unfit),
            (77, 1, Trouble::Refused),
        ] {
            let library = newest();
            with(|steam| (steam.init, steam.runs) = (answer, runs));
            assert_eq!(trouble(&library), expected, "{answer} {runs}");
            assert_eq!(said(), ["InitFlat"], "{answer} {runs}");
        }
        for (runs, expected) in [(1, Trouble::Refused), (0, Trouble::Closed)] {
            let mut library = newest();
            library.remove("SteamAPI_InitFlat");
            with(|steam| (steam.init, steam.runs) = (1, runs));
            assert_eq!(trouble(&library), expected);
            assert_eq!(said(), ["Init"]);
        }
    }

    #[test]
    fn without_the_workshop_steam_is_left_alone_again() {
        let library = newest();
        with(|steam| steam.no_ugc = true);
        assert_eq!(trouble(&library), Trouble::Refused);
        assert_eq!(said(), ["InitFlat", "v021", "Shutdown"]);
    }
}
