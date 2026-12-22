//! Where things are: the app's data, its bundled files, Windows' own programs.
//!
//! RGB Studio runs with admin rights, so it must never run a script from a
//! folder an ordinary program could write to. Only two places count:
//!   - the app's own bundled copy (resources\<folder>\<script>), and
//!   - the project folder, but only when this is a dev build launched from
//!     <project>\dist\win-unpacked (so script edits apply without a rebuild).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The files that came with the app.
#[derive(Debug, Clone)]
pub struct Paths {
    pub exe: PathBuf,
}

impl Paths {
    pub fn new(exe: PathBuf) -> Paths {
        Paths { exe }
    }

    fn folder(&self) -> &Path {
        self.exe.parent().unwrap_or(Path::new(""))
    }

    fn resources(&self) -> PathBuf {
        self.folder().join("resources")
    }

    /// Whether this is an installed copy or a finished build, not one that runs
    /// from Cargo's own folder. Only the former may put itself into Windows'
    /// scheduled task.
    pub fn packaged(&self) -> bool {
        self.resources().is_dir() && !self.folder().join(".cargo-lock").exists()
    }

    /// <project> when this is <project>\dist\win-unpacked\RGB Studio.exe.
    pub fn dev_root(&self) -> Option<PathBuf> {
        let named = |dir: &Path, name: &str| {
            dir.file_name()
                .is_some_and(|n: &OsStr| n.eq_ignore_ascii_case(name))
        };
        let folder = self.folder();
        let dist = folder.parent()?;
        let root = dist.parent()?;
        let ours = named(folder, "win-unpacked")
            && named(dist, "dist")
            && root.join("Cargo.toml").is_file()
            && root.join("app").join("tauri.conf.json").is_file();
        ours.then(|| root.to_path_buf())
    }

    /// A bundled file by its path with forward slashes, or the project's own in
    /// a dev build. None if it is missing.
    pub fn bundled(&self, file: &str) -> Option<PathBuf> {
        let within = |dir: PathBuf| file.split('/').fold(dir, |path, part| path.join(part));
        self.dev_root()
            .into_iter()
            .chain([self.resources()])
            .map(within)
            .find(|path| path.is_file())
    }
}

/// %APPDATA%\rgb-studio, the folder v1.1.1 used.
#[cfg(windows)]
pub fn data_dir() -> PathBuf {
    roaming().join("rgb-studio")
}

#[cfg(windows)]
pub fn roaming() -> PathBuf {
    known_folder(
        &windows::Win32::UI::Shell::FOLDERID_RoamingAppData,
        "APPDATA",
    )
}

#[cfg(windows)]
pub fn local() -> PathBuf {
    known_folder(
        &windows::Win32::UI::Shell::FOLDERID_LocalAppData,
        "LOCALAPPDATA",
    )
}

/// `variable` is only for when Windows doesn't say.
#[cfg(windows)]
fn known_folder(id: &windows::core::GUID, variable: &str) -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: the returned text is copied before it is freed.
    let found = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map(|path| {
            let text = path.to_string();
            CoTaskMemFree(Some(path.0 as *const _));
            text
        })
    };
    match found {
        Ok(Ok(path)) => path.into(),
        _ => std::env::var_os(variable).unwrap_or_default().into(),
    }
}

/// C:\Windows\System32. Windows' own programs are started by their full path,
/// so that nothing else with the same name can get our admin rights.
#[cfg(windows)]
pub fn system() -> PathBuf {
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: the length comes with the buffer.
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    match buffer.get(..length) {
        Some(path) if length > 0 => String::from_utf16_lossy(path).into(),
        _ => r"C:\Windows\System32".into(),
    }
}

/// C:\Windows
#[cfg(windows)]
pub fn windows() -> PathBuf {
    let system = system();
    system.parent().map(Path::to_path_buf).unwrap_or(system)
}

#[cfg(windows)]
pub fn powershell() -> PathBuf {
    system().join(r"WindowsPowerShell\v1.0\powershell.exe")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn dev_root_only_for_dist_win_unpacked() {
        let t = TestDir::new();
        let exe = t.file("dist/win-unpacked/RGB Studio.exe");
        assert_eq!(Paths::new(exe.clone()).dev_root(), None);
        t.file("Cargo.toml");
        assert_eq!(Paths::new(exe.clone()).dev_root(), None);
        t.file("app/tauri.conf.json");
        assert_eq!(Paths::new(exe).dev_root(), Some(t.0.clone()));
        // Windows doesn't tell upper from lower case.
        let exe = t.0.join("Dist/Win-Unpacked/RGB Studio.exe");
        assert_eq!(Paths::new(exe).dev_root(), Some(t.0.clone()));

        for other in [
            "RGB Studio.exe",
            "win-unpacked/RGB Studio.exe",
            "dist/other/RGB Studio.exe",
            "other/win-unpacked/RGB Studio.exe",
            "dist/win-unpacked/deeper/RGB Studio.exe",
        ] {
            assert_eq!(Paths::new(t.0.join(other)).dev_root(), None, "{other}");
        }
    }

    #[test]
    fn a_dev_build_takes_the_projects_scripts() {
        let t = TestDir::new();
        let exe = t.file("dist/win-unpacked/RGB Studio.exe");
        t.file("Cargo.toml");
        t.file("app/tauri.conf.json");
        let paths = Paths::new(exe);
        let bundled = t.file("dist/win-unpacked/resources/kraken/nzxt_kraken.py");
        assert_eq!(paths.bundled("kraken/nzxt_kraken.py"), Some(bundled));
        let live = t.file("kraken/nzxt_kraken.py");
        assert_eq!(paths.bundled("kraken/nzxt_kraken.py"), Some(live));
    }

    #[test]
    fn installed_copy_never_uses_outside_scripts() {
        let t = TestDir::new();
        let exe = t.file("Local/Programs/RGB Studio/RGB Studio.exe");
        // Everywhere v1.1.1 and older versions ever looked, and around it.
        for outside in [
            "Local/Programs/RGB Studio/kraken/nzxt_kraken.py",
            "Local/Programs/kraken/nzxt_kraken.py",
            "Local/kraken/nzxt_kraken.py",
            "kraken/nzxt_kraken.py",
        ] {
            t.file(outside);
        }
        t.file("Local/Cargo.toml");
        t.file("Local/app/tauri.conf.json");
        let paths = Paths::new(exe);
        assert_eq!(paths.bundled("kraken/nzxt_kraken.py"), None);
        let own = t.file("Local/Programs/RGB Studio/resources/kraken/nzxt_kraken.py");
        assert_eq!(paths.bundled("kraken/nzxt_kraken.py"), Some(own));
    }

    #[test]
    fn a_build_in_cargos_folder_is_not_packaged() {
        let t = TestDir::new();
        let exe = t.file("release/rgb-studio.exe");
        assert!(!Paths::new(exe.clone()).packaged());
        t.file("release/resources/bin/sensors.ps1");
        assert!(Paths::new(exe.clone()).packaged());
        t.file("release/.cargo-lock");
        assert!(!Paths::new(exe).packaged());
    }
}
