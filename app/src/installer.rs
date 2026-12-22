//! Runs a downloaded update. It gets our admin rights and lies in a folder that
//! every program of the user can write to, so it is held open from before the
//! check until the installer has ended: nobody can change, rename or replace it
//! meanwhile. An installer opens its own file again to unpack it, some time
//! after it was started.

use rgb_core::updater::{is_link, Installer};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;
use windows::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE};
use windows::Win32::Storage::FileSystem::{
    GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED, FILE_SHARE_READ,
};
use windows::Win32::System::Threading::GetCurrentProcess;

/// Checks the installer once more and starts it. It ends this app itself, and
/// is in no job of ours, so it goes on after that. Blocks while it reads.
///
/// Keep what this returns until our process ends. After an error the file is
/// free again for the next try.
pub fn run(installer: &Installer) -> Result<Held, String> {
    let held = Held::open(installer)?;
    held.start(&["/S", "--force-run"])
        .map_err(|e| format!("couldn\u{2019}t start the installer: {e}"))?;
    Ok(held)
}

/// A checked file that can't change for as long as this exists.
#[must_use]
pub struct Held {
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

    fn start(&self, args: &[&str]) -> io::Result<Child> {
        let installer = Command::new(self.path()?)
            .args(args)
            .current_dir(crate::paths::system())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        // Failing is no reason to stop: then the file is held by us alone.
        let _ = self.share_with(&installer);
        Ok(installer)
    }

    /// Has the installer hold the file as well. It never learns of this handle,
    /// so the file stays as it is until that process has ended, also when ours
    /// ends first.
    fn share_with(&self, installer: &Child) -> windows::core::Result<()> {
        let mut theirs = HANDLE::default();
        // SAFETY: all handles are open. The new one belongs to the other
        // process, so there is nothing to close here.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                HANDLE(self.file.as_raw_handle()),
                HANDLE(installer.as_raw_handle()),
                &mut theirs,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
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
        download_as(t, "cmd.exe")
    }

    fn download_as(t: &TestDir, program: &str) -> Installer {
        let path = t.file("updates/RGB-Studio-Setup-9.9.9.exe");
        let program = fs::read(crate::paths::system().join(program)).unwrap();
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

    fn assert_locked(t: &TestDir, file: &Path) {
        assert!(OpenOptions::new().write(true).open(file).is_err());
        assert!(fs::rename(file, t.0.join("moved.exe")).is_err());
        assert!(fs::rename(t.file("updates/other.exe"), file).is_err());
        assert!(fs::remove_file(file).is_err());
        // An installer reads its own file, and lets others read it too.
        let its_own = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(file);
        assert!(its_own.is_ok());
    }

    #[test]
    fn the_installer_stays_locked_after_the_start() {
        let t = TestDir::new();
        let installer = download(&t);
        let held = run(&installer).unwrap();
        // Also when that program has ended, and for as long as we hold it.
        sleep(Duration::from_millis(500));
        assert_locked(&t, &installer.path);
        drop(held);
    }

    #[test]
    fn a_running_installer_keeps_its_own_file_locked() {
        let t = TestDir::new();
        let installer = download_as(&t, "ping.exe");
        let held = Held::open(&installer).unwrap();
        let mut child = held.start(&["-n", "60", "127.0.0.1"]).unwrap();
        drop(held); // as when our process ends
        assert!(child.try_wait().unwrap().is_none());
        assert_locked(&t, &installer.path);
        child.kill().unwrap();
        child.wait().unwrap();
        fs::remove_file(&installer.path).unwrap();
    }

    #[test]
    fn an_installer_that_does_not_start_is_let_go() {
        let t = TestDir::new();
        let mut installer = download(&t);
        let content = b"not a program";
        fs::write(&installer.path, content).unwrap();
        let hash = Sha256::digest(content);
        installer.sha256 = hash.iter().map(|b| format!("{b:02x}")).collect();
        let error = run(&installer).err().unwrap();
        assert!(error.starts_with("couldn\u{2019}t start"), "{error}");
        fs::remove_file(&installer.path).unwrap(); // the next try writes it again
    }

    #[test]
    fn a_changed_installer_is_not_started() {
        let t = TestDir::new();
        let installer = download(&t);
        fs::write(&installer.path, "something else").unwrap();
        assert_eq!(
            run(&installer).err().unwrap(),
            "installer changed on disk - not installing it"
        );
        fs::remove_file(&installer.path).unwrap();
        let error = run(&installer).err().unwrap();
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
            run(&through).err().unwrap(),
            "the updates folder is a link - not installing from it"
        );
    }
}
