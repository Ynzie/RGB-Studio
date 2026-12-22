//! Runs a downloaded update. It gets our admin rights and lies in a folder that
//! every program of the user can write to, so it is held open while it is
//! checked and started: nobody can change, rename or replace it meanwhile.

use rgb_core::updater::{is_link, Installer};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED, FILE_SHARE_READ,
};

/// Checks the installer once more and starts it. It ends this app itself, and
/// is in no job of ours, so it goes on after that. Blocks while it reads.
pub fn run(installer: &Installer) -> Result<(), String> {
    let held = Held::open(installer)?;
    held.start(&["/S", "--force-run"])
        .map_err(|e| format!("couldn\u{2019}t start the installer: {e}"))?;
    Ok(())
}

/// A checked file that can't change for as long as this exists.
struct Held {
    file: File,
}

impl Held {
    fn open(installer: &Installer) -> Result<Held, String> {
        let folder = installer.path.parent().unwrap_or(Path::new(""));
        if is_link(folder) || is_link(&installer.path) {
            return Err("the updates folder is a link - not installing from it".into());
        }
        let mut file = open_for_us(&installer.path)
            .map_err(|e| format!("couldn\u{2019}t open the installer: {e}"))?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(length) => hash.update(&buffer[..length]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("couldn\u{2019}t read the installer: {e}")),
            }
        }
        let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if hash != installer.sha256 {
            return Err("installer changed on disk - not installing it".into());
        }
        Ok(Held { file })
    }

    /// Where the open file really is. A link that is put into the path by now
    /// leads nowhere else.
    fn path(&self) -> io::Result<PathBuf> {
        let mut buffer = vec![0u16; 32 * 1024];
        let handle = HANDLE(self.file.as_raw_handle());
        // SAFETY: the file is open, and the length comes with the buffer.
        let length =
            unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, FILE_NAME_NORMALIZED) };
        match buffer.get(..length as usize) {
            Some(path) if length > 0 => Ok(without_prefix(OsString::from_wide(path))),
            _ => Err(io::Error::last_os_error()),
        }
    }

    fn start(&self, args: &[&str]) -> io::Result<std::process::Child> {
        Command::new(self.path()?)
            .args(args)
            .current_dir(crate::paths::system())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    }
}

/// Others may read the file, not more. A virus scanner may hold a new file for
/// a moment, so this tries for a while.
fn open_for_us(path: &Path) -> io::Result<File> {
    let mut left = 20;
    loop {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(path);
        match file {
            Err(e) if e.kind() != io::ErrorKind::NotFound && left > 0 => {
                left -= 1;
                sleep(Duration::from_millis(250));
            }
            file => return file,
        }
    }
}

/// `\\?\C:\...` as an ordinary path. Installers don't expect the long form.
fn without_prefix(path: OsString) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}").into();
    }
    match text.strip_prefix(r"\\?\") {
        Some(plain) => plain.into(),
        None => path.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::fs;

    /// Any program will do; this one ends by itself without input.
    fn download(t: &TestDir) -> Installer {
        let path = t.file("updates/RGB-Studio-Setup-9.9.9.exe");
        let program = fs::read(crate::paths::system().join("cmd.exe")).unwrap();
        fs::write(&path, &program).unwrap();
        let hash = Sha256::digest(&program);
        Installer {
            path,
            sha256: hash.iter().map(|b| format!("{b:02x}")).collect(),
        }
    }

    #[test]
    fn nobody_can_change_the_installer_while_it_is_held() {
        let t = TestDir::new();
        let installer = download(&t);
        let held = Held::open(&installer).unwrap();
        let file = &installer.path;
        assert!(OpenOptions::new().write(true).open(file).is_err());
        assert!(OpenOptions::new().append(true).open(file).is_err());
        assert!(fs::remove_file(file).is_err());
        assert!(fs::rename(file, t.0.join("other.exe")).is_err());
        let other = t.file("updates/other.exe");
        assert!(fs::rename(&other, file).is_err());
        assert!(fs::read(file).is_ok());

        let mut child = held.start(&["/c", "exit", "7"]).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(7));
        drop(held);
        fs::rename(&other, file).unwrap();
    }

    #[test]
    fn a_changed_installer_is_not_started() {
        let t = TestDir::new();
        let installer = download(&t);
        fs::write(&installer.path, "something else").unwrap();
        assert_eq!(
            run(&installer).unwrap_err(),
            "installer changed on disk - not installing it"
        );
        fs::remove_file(&installer.path).unwrap();
        let error = run(&installer).unwrap_err();
        assert!(error.starts_with("couldn\u{2019}t open"), "{error}");
    }

    #[test]
    fn runs_from_where_the_file_really_is() {
        let t = TestDir::new();
        let installer = download(&t);
        let path = Held::open(&installer).unwrap().path().unwrap();
        assert!(!path.to_string_lossy().starts_with(r"\\?\"), "{path:?}");
        assert!(path.is_file(), "{path:?}");
        assert_eq!(without_prefix(r"\\?\C:\a b".into()), Path::new(r"C:\a b"));
        assert_eq!(
            without_prefix(r"\\?\UNC\pc\share\a".into()),
            Path::new(r"\\pc\share\a")
        );
    }

    #[test]
    fn a_linked_updates_folder_is_refused() {
        let t = TestDir::new();
        let installer = download(&t);
        let real = t.0.join("updates");
        let link = t.0.join("link");
        // Needs admin rights or developer mode; without them this can't be tried.
        if std::os::windows::fs::symlink_dir(&real, &link).is_err() || !is_link(&link) {
            eprintln!("no links here, not tested");
            return;
        }
        let through = Installer {
            path: link.join(installer.path.file_name().unwrap()),
            ..installer
        };
        assert_eq!(
            run(&through).unwrap_err(),
            "the updates folder is a link - not installing from it"
        );
    }
}
