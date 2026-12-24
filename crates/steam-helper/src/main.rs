//! Subscribes to Workshop items for RGB Studio, or ends such a subscription,
//! through the Steam that runs on this PC. A program of its own, because RGB Studio
//! has admin rights: those are nothing for a library that came with another program,
//! and Steam doesn't talk to one that has more rights than itself.
//!
//!     rgb-steam.exe <folder of Wallpaper Engine>
//!
//! See lines.rs for what it takes and says. It ends when its input does, and ten
//! seconds after its last work.

// All of it is only used on Windows. Elsewhere it is there for its tests.
#![cfg_attr(not(windows), allow(dead_code))]

mod api;
mod work;

#[cfg(all(test, windows))]
#[path = "../tests/made-up-steam/build.rs"]
mod made_up_steam;

#[cfg(windows)]
fn main() {
    program::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This part of RGB Studio runs on Windows only.");
}

#[cfg(windows)]
mod program {
    use crate::api::{Api, Library};
    use crate::work;
    use rgb_steam_lines::{read_lines, Order, Said, Trouble};
    use std::ffi::{c_void, CString};
    use std::path::{Path, PathBuf};
    use std::ptr::NonNull;
    use std::sync::mpsc::channel;
    use std::{env, io, thread};
    use windows::core::{Result, HSTRING, PCSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
    use windows::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenElevation,
        TokenIntegrityLevel, TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY,
    };
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    use windows::Win32::System::SystemServices::SECURITY_MANDATORY_MEDIUM_RID;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// Where it may be in Wallpaper Engine's folder.
    const PLACES: [&str; 2] = [r"bin\steam_api64.dll", "steam_api64.dll"];

    pub fn main() {
        if let Err(trouble) = serve() {
            println!("{}", Said::Failed(trouble));
        }
    }

    fn serve() -> std::result::Result<(), Trouble> {
        if !is_ordinary().unwrap_or(false) {
            return Err(Trouble::Admin);
        }
        let folder = env::args_os().nth(1).map(PathBuf::from);
        let folder = folder.filter(|folder| folder.is_absolute());
        let mut files = PLACES
            .iter()
            .filter_map(|place| Some(folder.as_ref()?.join(place)));
        let file = files.find(|file| file.is_file()).ok_or(Trouble::Missing)?;
        let library = Dll::load(&file).map_err(|_| Trouble::Unfit)?;
        // SAFETY: it is Valve's by its name and its place, and never unloaded.
        let steam = unsafe { Api::start(&library)? };

        let (tell, orders) = channel();
        // Not before Steam's libraries are loaded, as one that looks at the input
        // while it is read would wait for the next line. It ends with the program, or
        // with the input: then `orders` ends too.
        thread::spawn(move || {
            let _ = read_lines(io::stdin(), |line| {
                Order::read(line).is_none_or(|order| tell.send(order).is_ok())
            });
        });
        work::run(&steam, &orders, io::stdout());
        Ok(())
    }

    /// A library that stays loaded until the program ends.
    pub struct Dll(HMODULE);

    impl Dll {
        /// What it needs itself is only looked for beside it and in Windows' own
        /// folder, not in the current one or in PATH. The path has to be absolute.
        pub fn load(file: &Path) -> Result<Dll> {
            let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
            // SAFETY: takes a text. What the library does when it is loaded is
            // Valve's.
            unsafe { LoadLibraryExW(&HSTRING::from(file), None, flags).map(Dll) }
        }
    }

    impl Library for Dll {
        fn find(&self, name: &str) -> Option<NonNull<c_void>> {
            let name = CString::new(name).ok()?;
            // SAFETY: the library is loaded, and the text ends with a zero.
            let found = unsafe { GetProcAddress(self.0, PCSTR(name.as_ptr().cast())) };
            NonNull::new(found? as *mut c_void)
        }
    }

    /// Whether this program has the rights of any other: neither an admin's nor
    /// more than those that the user's programs have.
    pub fn is_ordinary() -> Result<bool> {
        let mut elevation = TOKEN_ELEVATION::default();
        // More than such a label needs, and aligned for it.
        let mut label = [0usize; 16];
        // SAFETY: the sizes are those of what Windows writes to. It has put the
        // label's structure there, and its SID has at least one part.
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
            let asked = ask(token, TokenElevation, &mut elevation)
                .and_then(|()| ask(token, TokenIntegrityLevel, &mut label));
            let _ = CloseHandle(token);
            asked?;
            let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
            let last = u32::from(*GetSidSubAuthorityCount(sid)) - 1;
            let level = *GetSidSubAuthority(sid, last);
            Ok(elevation.TokenIsElevated == 0 && level <= SECURITY_MANDATORY_MEDIUM_RID as u32)
        }
    }

    /// # Safety
    /// The token has to be open, and `T` what Windows answers this with or a buffer.
    unsafe fn ask<T>(token: HANDLE, what: TOKEN_INFORMATION_CLASS, answer: &mut T) -> Result<()> {
        let mut size = size_of::<T>() as u32;
        let into: *mut T = answer;
        GetTokenInformation(token, what, Some(into.cast()), size, &mut size)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::made_up_steam::build;
        use crate::work::Steam;

        /// A folder for one test, gone when it ends but for what was loaded from it.
        struct TestDir(PathBuf);

        impl TestDir {
            fn new(name: &str) -> TestDir {
                let name = format!("rgb-steam-{}-{name}", std::process::id());
                let dir = env::temp_dir().join(name);
                std::fs::create_dir_all(&dir).unwrap();
                TestDir(dir)
            }

            fn library(&self) -> Dll {
                Dll::load(&self.0.join(PLACES[0])).unwrap()
            }
        }

        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn a_real_library_is_asked_for_an_item() {
            for (name, cfg) in [("newest", None), ("older", Some("older"))] {
                let dir = TestDir::new(name);
                build(&dir.0, cfg);
                let library = dir.library();
                assert_eq!(library.find("SteamAPI_InitFlat").is_some(), cfg.is_none());
                assert!(library.find("SteamAPI_Init").is_some());
                assert!(library.find("SteamAPI_SteamUGC_v022").is_none());
                // SAFETY: its functions are of the kinds that Valve's has.
                let steam = unsafe { Api::start(&library) }.unwrap();
                assert!(steam.is_running());
                assert_eq!(steam.state(5), 0);
                steam.breathe();
                steam.subscribe(5);
                assert_eq!(steam.state(5), 1 | 8 | 16);
                assert_eq!(steam.download(5), Some((500_000_000, 4_000_000_000)));
                assert_eq!(steam.download(6), None);
                steam.unsubscribe(5);
                assert_eq!(steam.state(5), 0);
            }
        }

        #[test]
        fn a_library_that_lacks_something_is_unfit() {
            let dir = TestDir::new("lacking");
            build(&dir.0, Some("lacking"));
            // One of Windows' own has none of the functions.
            let other = Dll::load(Path::new(r"C:\Windows\System32\version.dll")).unwrap();
            for library in [dir.library(), other] {
                // SAFETY: what they have is of the right kinds.
                let steam = unsafe { Api::start(&library) };
                assert_eq!(steam.err(), Some(Trouble::Unfit));
            }
        }

        #[test]
        fn a_file_that_is_no_library_is_not_loaded() {
            let dir = TestDir::new("nonsense");
            let file = dir.0.join("steam_api64.dll");
            for text in ["", "MZ", "This is no library."] {
                std::fs::write(&file, text).unwrap();
                assert!(Dll::load(&file).is_err(), "{text:?}");
            }
            assert!(Dll::load(&dir.0.join("missing.dll")).is_err());
        }
    }
}
