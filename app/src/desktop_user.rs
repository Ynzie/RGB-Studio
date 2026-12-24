//! Starts a program with the rights of the user at the desktop. RGB Studio runs
//! as admin, and what shows wallpapers must not: they come from strangers.

use std::ffi::{OsStr, OsString};
#[cfg(any(windows, test))]
use std::fs::{File, OpenOptions};
#[cfg(any(windows, test))]
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The command line for these arguments, as Windows programs take it apart.
pub fn command_line(exe: &Path, args: &[OsString]) -> OsString {
    // A path can't have a quote in it.
    let mut line = OsString::from("\"");
    line.push(exe);
    line.push("\"");
    for arg in args {
        line.push(" ");
        line.push(quote(arg));
    }
    line
}

/// Backslashes only have a meaning in front of a quote. Each is doubled there.
fn quote(arg: &OsStr) -> OsString {
    let bytes = arg.as_encoded_bytes();
    if !bytes.is_empty() && !bytes.iter().any(|b| matches!(b, b' ' | b'\t' | b'"')) {
        return arg.into();
    }
    let mut quoted = vec![b'"'];
    let mut backslashes = 0;
    for &byte in bytes {
        if byte == b'"' {
            quoted.extend(vec![b'\\'; backslashes + 1]);
        }
        backslashes = if byte == b'\\' { backslashes + 1 } else { 0 };
        quoted.push(byte);
    }
    quoted.extend(vec![b'\\'; backslashes]);
    quoted.push(b'"');
    // SAFETY: the bytes of an OsStr, with only ASCII added between characters.
    unsafe { OsString::from_encoded_bytes_unchecked(quoted) }
}

/// A log that has become longer than this while its program runs is shortened.
#[cfg(any(windows, test))]
const LOG_LIMIT: u64 = 1024 * 1024;
/// What is left of it then: more than anybody reads to find out why the program
/// has ended.
#[cfg(any(windows, test))]
const LOG_REST: u64 = 128 * 1024;

/// Written anew, so that no older reason is taken for this start's. What the
/// program prints is always added at the end, also after `shorten`.
#[cfg(any(windows, test))]
fn open_log(path: &Path) -> io::Result<File> {
    File::create(path)?;
    OpenOptions::new().append(true).open(path)
}

/// Takes out all but the last lines of a log that is too long. A program may be
/// writing to it.
#[cfg(any(windows, test))]
fn shorten(path: &Path) -> io::Result<()> {
    let mut log = OpenOptions::new().read(true).write(true).open(path)?;
    let length = log.metadata()?.len();
    if length <= LOG_LIMIT {
        return Ok(());
    }
    log.seek(SeekFrom::Start(length - LOG_REST))?;
    let mut rest = Vec::new();
    (&log).take(LOG_REST).read_to_end(&mut rest)?;
    let line = rest.iter().position(|&byte| byte == b'\n');
    log.set_len(0)?;
    let mut end = OpenOptions::new().append(true).open(path)?;
    end.write_all(&rest[line.map_or(0, |line| line + 1)..])
}

#[cfg(windows)]
pub use process::{
    as_user, local_app_data, open, start, start_to_talk, StartError, Started, Talk, User,
};

#[cfg(windows)]
mod process {
    use super::*;
    use crate::job::{Apart, Job, Process};
    use std::ffi::c_void;
    use std::io::{pipe, PipeReader, PipeWriter};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;
    use tokio::sync::watch;
    use windows::core::{Error, Result, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        SetHandleInformation, GENERIC_ALL, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
    use windows::Win32::Security::{
        AddAccessAllowedAce, CreateRestrictedToken, CreateWellKnownSid, DuplicateTokenEx,
        GetLengthSid, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
        ImpersonateLoggedOnUser, InitializeAcl, RevertToSelf, SecurityImpersonation,
        SetTokenInformation, TokenDefaultDacl, TokenElevation, TokenIntegrityLevel, TokenOwner,
        TokenPrimary, TokenUser, WinLocalSystemSid, WinMediumLabelSid, ACL, ACL_REVISION,
        LUA_TOKEN, PSID, SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE, TOKEN_ELEVATION,
        TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER,
        WELL_KNOWN_SID_TYPE,
    };
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows::Win32::System::SystemServices::{
        SECURITY_MANDATORY_MEDIUM_RID, SE_GROUP_INTEGRITY,
    };
    use windows::Win32::System::Threading::{
        CreateProcessWithTokenW, GetExitCodeProcess, GetProcessId, OpenProcess, OpenProcessToken,
        ResumeThread, TerminateProcess, WaitForMultipleObjects, WaitForSingleObject,
        CREATE_NO_WINDOW, CREATE_PROCESS_LOGON_FLAGS, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
        INFINITE, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        STARTF_USESTDHANDLES, STARTUPINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

    /// Between two looks at how long a running program's log is.
    const LOOK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 180_000 });

    /// What CreateProcessWithTokenW takes, in UTF-16 units.
    const LINE_LIMIT: usize = 1024;

    #[derive(Debug)]
    pub enum StartError {
        /// Explorer isn't there (yet), so nobody knows who is at the desktop.
        NoDesktop,
        Failed(String),
    }

    fn failed(what: &str) -> impl FnOnce(Error) -> StartError + '_ {
        move |e| StartError::Failed(format!("{what}: {e}"))
    }

    /// Starts a program as the user whose desktop this is, without admin rights,
    /// in its own folder and without a console window. It has the user's
    /// environment variables, and those in `env` on top of them or in their
    /// place. What it prints goes to `log`, which is written anew, with the rights
    /// of that user. It ends when the desktop does, which takes every window that
    /// was put into it along. Only works with admin rights, and blocks for a
    /// moment.
    pub fn start(
        exe: &Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
        log: Option<&Path>,
        job: &Job,
    ) -> std::result::Result<Started, StartError> {
        let streams = log.map_or(Streams::Nothing, Streams::Log);
        start_at(desktop(), exe, args, env, streams, job)
    }

    /// Our ends of what a program reads and prints. Whoever has them may be kept
    /// waiting by it: by `said` until it prints something, and by `tell` once it has
    /// much to read.
    pub struct Talk {
        /// Its input. It ends for the program when this is dropped.
        pub tell: PipeWriter,
        /// What it prints, but not as errors: those are lost. It ends with the
        /// program, unless another has got hold of it.
        pub said: PipeReader,
    }

    /// Like `start`, for a program that we talk to.
    pub fn start_to_talk(
        exe: &Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
        job: &Job,
    ) -> std::result::Result<(Started, Talk), StartError> {
        // Only the program's own ends are for others, and only until it has them.
        // Ours would keep the talk going after we have ended it.
        let theirs = |end: OwnedHandle| shared(Ok(end.into())).map_err(failed("a pipe"));
        let broken = |e: io::Error| failed("a pipe")(e.into());
        let (input, tell) = pipe().map_err(broken)?;
        let (said, output) = pipe().map_err(broken)?;
        let streams = Streams::Talk {
            input: theirs(input.into())?,
            output: theirs(output.into())?,
        };
        let started = start_at(desktop(), exe, args, env, streams, job)?;
        Ok((started, Talk { tell, said }))
    }

    /// What a program reads from and prints to.
    pub(super) enum Streams<'a> {
        Nothing,
        Log(&'a Path),
        /// Its ends of what we talk through.
        Talk {
            input: File,
            output: File,
        },
    }

    pub(super) fn start_at(
        desktop: std::result::Result<Desktop, StartError>,
        exe: &Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
        streams: Streams,
        job: &Job,
    ) -> std::result::Result<Started, StartError> {
        let line = line_for(exe, args)?;
        let ours = env.iter().map(|(name, value)| variable(name, value));
        let ours = ours.collect::<std::result::Result<Vec<_>, _>>()?;

        let Desktop {
            token,
            lowered,
            explorer,
        } = desktop?;
        let user = User(Arc::new(token));
        let users = users_variables(&user.0).map_err(failed("the user's environment"))?;
        let environment = environment_block(users, ours);
        let nothing = nothing()?;
        let (log, talk) = match streams {
            Streams::Nothing => (None, None),
            Streams::Log(log) => (Some(log), None),
            Streams::Talk { input, output } => (None, Some((input, output))),
        };
        // A program that works matters more than its log.
        let opened = |log| shared(user.with_rights(|| open_log(log))?);
        let look_after = log.map(|log| (user.clone(), log.to_path_buf()));
        let (log, log_error) = match log.map(opened) {
            Some(Ok(log)) => (Some(log), None),
            Some(Err(e)) => (None, Some(e.to_string())),
            None => (None, None),
        };
        let printed = log.as_ref().unwrap_or(&nothing);
        let streams = match &talk {
            Some((input, output)) => [input, output, &nothing],
            None => [&nothing, printed, printed],
        };
        let (process, thread) = create(&user.0, exe, line, &environment, streams)?;

        // From here on it is ended on every way out but the last. Only if we were
        // killed ourselves before it is in the job, it would stay, suspended.
        // This call can't start a program in a job, so there is no way around.
        let (tell, ended) = watch::channel(None);
        let look_after = look_after.filter(|_| log_error.is_none());
        let mut started = Started {
            lowered,
            log_error,
            user,
            process: Arc::new(process),
            desktop_ended: Arc::default(),
            family: None,
            ended,
        };
        let family = job
            .add_apart(&started)
            .map_err(failed("tying it to RGB Studio"))?;
        started.family = Some(family.clone());
        let process = started.process.clone();
        let desktop_ended = started.desktop_ended.clone();
        thread::Builder::new()
            .name("wait for a program".into())
            .spawn(move || {
                let look = || {
                    if let Some((user, log)) = &look_after {
                        // If that fails, the next look may do it.
                        let _ = user.with_rights(|| shorten(log));
                    }
                };
                if ends_later(&process, &explorer, look) {
                    desktop_ended.store(true, Relaxed);
                    family.end();
                }
                let code = exit_code(&process);
                family.end(); // what it has left behind
                tell.send_replace(code);
            })
            .map_err(|e| failed("waiting for it")(e.into()))?;
        let_run(&thread)?;
        Ok(started)
    }

    /// Opens a program of the user's own, such as Steam, as the user whose desktop
    /// this is and without admin rights, like `start`. But it isn't one of ours: it
    /// goes on when RGB Studio ends. Blocks for a moment.
    pub fn open(exe: &Path, args: &[OsString]) -> std::result::Result<(), StartError> {
        let line = line_for(exe, args)?;
        let token = desktop()?.token;
        let users = users_variables(&token).map_err(failed("the user's environment"))?;
        let environment = environment_block(users, Vec::new());
        let nothing = nothing()?;
        let (process, thread) = create(&token, exe, line, &environment, [&nothing; 3])?;
        let_run(&thread).inspect_err(|_| {
            // SAFETY: the handle is open. Nothing of it has run yet.
            let _ = unsafe { TerminateProcess(handle(&process), 1) };
        })
    }

    /// The command line, with a zero at its end.
    fn line_for(exe: &Path, args: &[OsString]) -> std::result::Result<Vec<u16>, StartError> {
        let mut line: Vec<u16> = command_line(exe, args).encode_wide().collect();
        if line.len() > LINE_LIMIT {
            return Err(StartError::Failed(format!(
                "the command line has {} characters, and Windows takes {LINE_LIMIT} here. \
                 A shorter path would help",
                line.len()
            )));
        }
        line.push(0);
        Ok(line)
    }

    /// What a program reads from and writes to that shouldn't do either.
    fn nothing() -> std::result::Result<File, StartError> {
        let nothing = shared(File::options().read(true).write(true).open("NUL"));
        nothing.map_err(failed("NUL"))
    }

    /// Makes a process with these rights that doesn't run yet, and its thread. The
    /// streams: what it reads, what it prints, and what it prints as errors.
    fn create(
        token: &OwnedHandle,
        exe: &Path,
        mut line: Vec<u16>,
        environment: &[u16],
        [input, output, errors]: [&File; 3],
    ) -> std::result::Result<(OwnedHandle, OwnedHandle), StartError> {
        let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();
        let how = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: HANDLE(input.as_raw_handle()),
            hStdOutput: HANDLE(output.as_raw_handle()),
            hStdError: HANDLE(errors.as_raw_handle()),
            ..Default::default()
        };
        let folder = HSTRING::from(exe.parent().unwrap_or(Path::new("")));
        let mut made = PROCESS_INFORMATION::default();
        // SAFETY: all texts and handles outlive the call. The two handles it
        // makes are only ours.
        unsafe {
            CreateProcessWithTokenW(
                handle(token),
                CREATE_PROCESS_LOGON_FLAGS(0), // the user's profile is loaded
                &HSTRING::from(exe),
                Some(PWSTR(line.as_mut_ptr())),
                CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                Some(environment.as_ptr().cast()),
                &folder,
                &how,
                &mut made,
            )
            .map_err(failed("starting it as the desktop's user"))?;
            Ok((owned(made.hProcess), owned(made.hThread)))
        }
    }

    /// Lets a process run that was just made.
    fn let_run(thread: &OwnedHandle) -> std::result::Result<(), StartError> {
        // SAFETY: the handle is open.
        if unsafe { ResumeThread(handle(thread)) } == u32::MAX {
            return Err(failed("letting it run")(Error::from_thread()));
        }
        Ok(())
    }

    /// Does something with the rights of the user whose desktop this is, in place of
    /// ours: `User::with_rights`.
    pub fn as_user<T>(work: impl FnOnce() -> T) -> std::result::Result<T, StartError> {
        let user = User(Arc::new(desktop()?.token));
        user.with_rights(work).map_err(failed("the user's rights"))
    }

    /// Where the programs of the user whose desktop this is keep their files.
    /// It can be another user than ours.
    pub fn local_app_data() -> std::result::Result<PathBuf, StartError> {
        let token = desktop()?.token;
        let users = users_variables(&token).map_err(failed("the user's environment"))?;
        let is_it = |variable: &&Variable| {
            String::from_utf16_lossy(name(variable)).eq_ignore_ascii_case("LOCALAPPDATA")
        };
        let found = users.iter().find(is_it);
        let found = found.map(|v| PathBuf::from(OsString::from_wide(&v[name(v).len() + 1..])));
        let found = found.filter(|folder| folder.is_absolute());
        found.ok_or_else(|| StartError::Failed("the user's own folder is unknown".into()))
    }

    /// Blocks until one of them has ended, and does something now and then until
    /// that. Whether it is only the other one.
    fn ends_later(process: &OwnedHandle, other: &OwnedHandle, meanwhile: impl Fn()) -> bool {
        let both = [handle(process), handle(other)];
        loop {
            // SAFETY: the handles are open.
            let first =
                unsafe { WaitForMultipleObjects(&both, false, LOOK_EVERY.as_millis() as u32) };
            if first != WAIT_TIMEOUT {
                return first.0 == WAIT_OBJECT_0.0 + 1;
            }
            meanwhile();
        }
    }

    /// Blocks until it has ended.
    fn exit_code(process: &OwnedHandle) -> Option<i32> {
        let mut code = 0;
        // SAFETY: the handle is open.
        unsafe {
            WaitForSingleObject(handle(process), INFINITE);
            GetExitCodeProcess(handle(process), &mut code).ok()?;
        }
        Some(code as i32)
    }

    /// A running program. It ends when this is dropped. Whatever way it ends,
    /// what it has started ends with it.
    pub struct Started {
        /// Explorer has admin rights here, and the program got less than that.
        /// Windows doesn't let it put a window into one of Explorer's then.
        pub lowered: bool,
        /// Why nothing is written to the log.
        pub log_error: Option<String>,
        /// As whom it runs.
        pub user: User,
        process: Arc<OwnedHandle>,
        desktop_ended: Arc<AtomicBool>,
        family: Option<Apart>,
        ended: watch::Receiver<Option<i32>>,
    }

    impl Started {
        /// Until it has ended. Its exit code, if Windows tells.
        pub async fn wait(&mut self) -> Option<i32> {
            let ended = self.ended.wait_for(Option::is_some).await;
            ended.ok().and_then(|code| *code)
        }

        /// Whether it was ended because Explorer has ended.
        pub fn desktop_ended(&self) -> bool {
            self.desktop_ended.load(Relaxed)
        }

        /// Its process id, or 0 if Windows doesn't tell.
        pub fn id(&self) -> u32 {
            // SAFETY: the handle is open.
            unsafe { GetProcessId(handle(&self.process)) }
        }

        /// Ends it, without waiting for that.
        pub fn kill(&mut self) {
            match &self.family {
                Some(family) => family.end(),
                // SAFETY: the handle is open. Fails only if it has ended already.
                None => drop(unsafe { TerminateProcess(handle(&self.process), 1) }),
            }
        }
    }

    impl Drop for Started {
        fn drop(&mut self) {
            self.kill();
        }
    }

    impl Process for Started {
        fn handle(&self) -> Option<RawHandle> {
            Some(self.process.as_raw_handle())
        }
    }

    fn handle(owned: &OwnedHandle) -> HANDLE {
        HANDLE(owned.as_raw_handle())
    }

    /// # Safety
    /// The handle must be open, and nobody else may close it.
    unsafe fn owned(handle: HANDLE) -> OwnedHandle {
        OwnedHandle::from_raw_handle(handle.0)
    }

    /// Lets a program that we start have this file.
    fn shared(file: io::Result<File>) -> Result<File> {
        let file = file?;
        let handle = HANDLE(file.as_raw_handle());
        // SAFETY: the handle is open.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)? };
        Ok(file)
    }

    /// "NAME=value", in UTF-16.
    type Variable = Vec<u16>;

    fn variable(name: &OsStr, value: &OsStr) -> std::result::Result<Variable, StartError> {
        let name_is_fine = !name.is_empty() && !name.encode_wide().any(|c| c == u16::from(b'='));
        let variable: Variable = name
            .encode_wide()
            .chain([u16::from(b'=')])
            .chain(value.encode_wide())
            .collect();
        // A zero would end it, and what follows would be a variable of its own.
        if !name_is_fine || variable.contains(&0) {
            let name = name.to_string_lossy();
            return Err(StartError::Failed(format!("no variable can be {name:?}")));
        }
        Ok(variable)
    }

    fn name(variable: &Variable) -> &[u16] {
        // Windows has some that begin with "=", for the folder of each drive.
        let end = variable.iter().skip(1).position(|&c| c == u16::from(b'='));
        &variable[..end.map_or(variable.len(), |end| end + 1)]
    }

    /// The environment variables of a user.
    fn users_variables(token: &OwnedHandle) -> Result<Vec<Variable>> {
        let mut block = std::ptr::null_mut();
        let mut variables = Vec::new();
        // SAFETY: the handle is open. The block is a row of texts, with an empty
        // one at its end. They are copied before it is freed.
        unsafe {
            CreateEnvironmentBlock(&mut block, Some(handle(token)), false)?;
            let mut at = PCWSTR(block.cast());
            while !at.as_wide().is_empty() {
                variables.push(at.as_wide().to_vec());
                at = PCWSTR(at.0.add(at.as_wide().len() + 1));
            }
            let _ = DestroyEnvironmentBlock(block);
        }
        Ok(variables)
    }

    /// What a program is started with: the user's variables, and ours on top of
    /// them or in their place. Windows takes no notice of upper and lower case in
    /// a name, and wants them sorted that way.
    pub(super) fn environment_block(users: Vec<Variable>, ours: Vec<Variable>) -> Vec<u16> {
        // SAFETY: only compares.
        let compare =
            |a: &Variable, b: &Variable| unsafe { CompareStringOrdinal(name(a), name(b), true) };
        let mut all = users;
        for variable in ours {
            all.retain(|other| compare(other, &variable) != CSTR_EQUAL);
            all.push(variable);
        }
        all.sort_by(|a, b| compare(a, b).0.cmp(&CSTR_EQUAL.0));
        let mut block = Vec::new();
        for variable in all {
            block.extend(variable);
            block.push(0);
        }
        block.push(0);
        block
    }

    // ---------- the rights ----------

    /// The user whose desktop this is, with the rights of an ordinary program.
    #[derive(Clone)]
    pub struct User(pub(super) Arc<OwnedHandle>);

    impl User {
        /// Does something with that user's rights in place of ours. They count on
        /// this thread only, and only until it is done.
        pub fn with_rights<T>(&self, work: impl FnOnce() -> T) -> Result<T> {
            struct Ours;
            impl Drop for Ours {
                fn drop(&mut self) {
                    // SAFETY: only about this thread.
                    if unsafe { RevertToSelf() }.is_err() {
                        // Nothing may go on with rights that aren't its own.
                        std::process::abort();
                    }
                }
            }
            // SAFETY: the handle is open.
            unsafe { ImpersonateLoggedOnUser(handle(&self.0))? };
            let _ours = Ours; // also after a panic
            Ok(work())
        }
    }

    pub(super) struct Desktop {
        /// The rights of its user: those of Explorer, never more than an ordinary
        /// program has.
        pub token: OwnedHandle,
        /// Whether some had to be taken away for that.
        pub lowered: bool,
        /// The process whose windows it is.
        pub explorer: OwnedHandle,
    }

    pub(super) fn desktop() -> std::result::Result<Desktop, StartError> {
        let mut process = 0;
        // SAFETY: only asks. Without such a window the process stays 0.
        unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut process)) };
        if process == 0 {
            return Err(StartError::NoDesktop);
        }
        let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        // SAFETY: the handle is only ours.
        let explorer = unsafe { OpenProcess(rights, false, process).map(|h| owned(h)) };
        let explorer = explorer.map_err(failed("Explorer"))?;
        let token = token_of(&explorer).map_err(failed("the rights of the desktop's user"))?;
        let mut desktop = Desktop {
            token,
            lowered: false,
            explorer,
        };
        if is_ordinary(&desktop.token).map_err(failed("looking at the desktop's rights"))? {
            return Ok(desktop);
        }
        // With UAC switched off, Explorer is admin too.
        desktop.token = lowered(&desktop.token).map_err(failed("taking the admin rights away"))?;
        desktop.lowered = true;
        match is_ordinary(&desktop.token) {
            Ok(true) => Ok(desktop),
            _ => Err(StartError::Failed("the admin rights didn't go away".into())),
        }
    }

    /// A copy of a process's token, to start others with.
    pub(super) fn token_of(process: &OwnedHandle) -> Result<OwnedHandle> {
        // SAFETY: every handle is only ours, and closed when it is dropped.
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(handle(process), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token)?;
            let token = owned(token);
            let mut copy = HANDLE::default();
            DuplicateTokenEx(
                handle(&token),
                TOKEN_QUERY
                    | TOKEN_DUPLICATE
                    | TOKEN_ASSIGN_PRIMARY
                    | TOKEN_ADJUST_DEFAULT
                    | TOKEN_ADJUST_SESSIONID,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut copy,
            )?;
            Ok(owned(copy))
        }
    }

    /// Room for an answer that points to a SID, and for that SID.
    type Answer = [usize; 16];

    /// For some answers `T` must have exactly the right size.
    ///
    /// # Safety
    /// `T` has to be what Windows answers this with, or an `Answer`.
    pub(super) unsafe fn ask<T>(
        token: &OwnedHandle,
        what: TOKEN_INFORMATION_CLASS,
        answer: &mut T,
    ) -> Result<()> {
        let mut size = size_of::<T>() as u32;
        let into: *mut T = answer;
        GetTokenInformation(handle(token), what, Some(into.cast()), size, &mut size)
    }

    /// Whether a program with these rights is neither admin nor above others.
    fn is_ordinary(token: &OwnedHandle) -> Result<bool> {
        let mut elevation = TOKEN_ELEVATION::default();
        let mut label = Answer::default();
        // SAFETY: the first is the structure for that, the second an `Answer`.
        unsafe {
            ask(token, TokenElevation, &mut elevation)?;
            ask(token, TokenIntegrityLevel, &mut label)?;
        }
        // SAFETY: Windows has put that structure there, and its SID has at least
        // one part.
        let level = unsafe {
            let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
            let last = u32::from(*GetSidSubAuthorityCount(sid)) - 1;
            *GetSidSubAuthority(sid, last)
        };
        Ok(elevation.TokenIsElevated == 0 && level <= SECURITY_MANDATORY_MEDIUM_RID as u32)
    }

    /// Room for a SID of any length.
    type Sid = [u32; 17];

    fn well_known(kind: WELL_KNOWN_SID_TYPE, sid: &mut Sid) -> Result<PSID> {
        let mut size = size_of::<Sid>() as u32;
        let made = PSID(sid.as_mut_ptr().cast());
        // SAFETY: the size is that of the buffer.
        unsafe { CreateWellKnownSid(kind, None, Some(made), &mut size)? };
        Ok(made)
    }

    /// What Windows itself leaves of an admin's rights for ordinary programs.
    fn lowered(token: &OwnedHandle) -> Result<OwnedHandle> {
        let set = |token: &OwnedHandle, what, value: *const c_void, size: usize| {
            // SAFETY: all callers give a structure of that kind with its size.
            unsafe { SetTokenInformation(handle(token), what, value, size as u32) }
        };
        let mut less = HANDLE::default();
        // SAFETY: the new handle is only ours.
        let less = unsafe {
            CreateRestrictedToken(handle(token), LUA_TOKEN, None, None, None, &mut less)?;
            owned(less)
        };

        let mut sid = Sid::default();
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: well_known(WinMediumLabelSid, &mut sid)?,
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        // SAFETY: the SID was just made.
        let size = size_of_val(&label) + unsafe { GetLengthSid(label.Label.Sid) } as usize;
        set(&less, TokenIntegrityLevel, (&raw const label).cast(), size)?;

        // What it makes belongs to the user, not to the administrators, or it
        // couldn't use its own things.
        let mut answer = Answer::default();
        // SAFETY: it is an `Answer`.
        unsafe { ask(&less, TokenUser, &mut answer)? };
        // SAFETY: Windows has put that structure there.
        let user = unsafe { (*answer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let owner = TOKEN_OWNER { Owner: user };
        let size = size_of_val(&owner);
        set(&less, TokenOwner, (&raw const owner).cast(), size)?;

        let mut sid = Sid::default();
        let system = well_known(WinLocalSystemSid, &mut sid)?;
        let mut list = [0u32; 64]; // more than two entries need
        let entries = list.as_mut_ptr().cast::<ACL>();
        // SAFETY: the size is that of the buffer, and both SIDs are valid.
        unsafe {
            InitializeAcl(entries, size_of_val(&list) as u32, ACL_REVISION)?;
            AddAccessAllowedAce(entries, ACL_REVISION, GENERIC_ALL.0, system)?;
            AddAccessAllowedAce(entries, ACL_REVISION, GENERIC_ALL.0, user)?;
        }
        let access = TOKEN_DEFAULT_DACL {
            DefaultDacl: entries,
        };
        let size = size_of_val(&access);
        set(&less, TokenDefaultDacl, (&raw const access).cast(), size)?;
        Ok(less)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    fn line(args: &[&str]) -> OsString {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        command_line(Path::new(r"C:\RGB Studio\player.exe"), &args)
    }

    #[test]
    fn command_line_quotes_as_windows_reads_it() {
        for (arg, quoted) in [
            ("--mute", "--mute"),
            (r"\\.\DISPLAY1", r"\\.\DISPLAY1"),
            (r"D:\my wallpapers\a.png", r#""D:\my wallpapers\a.png""#),
            ("a\tb", "\"a\tb\""),
            ("", r#""""#),
            (r#"say "hi""#, r#""say \"hi\"""#),
            (r#"a\"b"#, r#""a\\\"b""#),
            (r"C:\dir\", r"C:\dir\"),
            (r"C:\my dir\", r#""C:\my dir\\""#),
            (r"C:\my dir\\", r#""C:\my dir\\\\""#),
            ("Grüße 日本", "\"Grüße 日本\""),
            ("ü", "ü"),
        ] {
            let expected = format!(r#""C:\RGB Studio\player.exe" {quoted}"#);
            assert_eq!(line(&[arg]), *expected, "{arg}");
        }
        assert_eq!(line(&[]), r#""C:\RGB Studio\player.exe""#);
        let expected = r#""C:\RGB Studio\player.exe" a "" "b c""#;
        assert_eq!(line(&["a", "", "b c"]), expected);
    }

    #[test]
    fn a_log_that_is_too_long_keeps_its_end() {
        let dir = TestDir::new();
        let path = dir.file("log.txt");
        std::fs::write(&path, "Error: of the last start\n").unwrap();
        let mut log = open_log(&path).unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        assert_eq!(read(), "");
        log.write_all(b"begin\n").unwrap();
        shorten(&path).unwrap();
        assert_eq!(read(), "begin\n");

        log.write_all(&b"\xc3\xa4 frame was not drawn\n".repeat(60_000))
            .unwrap();
        log.write_all(b"Error: the last word\n").unwrap();
        assert!(log.metadata().unwrap().len() > LOG_LIMIT);
        shorten(&path).unwrap();
        // The program writes on, with the file it has.
        log.write_all(b"bye\n").unwrap();
        let said = read();
        assert!(said.len() as u64 <= LOG_REST + 4, "{}", said.len());
        assert!(said.len() as u64 > LOG_REST - 100, "{}", said.len());
        assert!(said.starts_with("\u{e4} frame was not drawn\n"));
        assert!(said.ends_with("drawn\nError: the last word\nbye\n"));
        drop(log);
        std::fs::remove_file(&path).unwrap();
        assert!(shorten(&path).is_err() && !path.exists());
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::process::Streams;
    use super::*;
    use crate::job::{quiet, Job};
    use crate::testdir::TestDir;
    use crate::{launcher, paths};
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::process::Stdio;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::time::{sleep, timeout};
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Foundation::{LocalFree, HANDLE, HLOCAL, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Security::{
        GetSidIdentifierAuthority, GetSidSubAuthority, GetSidSubAuthorityCount,
        LookupPrivilegeNameW, TokenElevation, TokenGroups, TokenImpersonationLevel,
        TokenIntegrityLevel, TokenOwner, TokenPrivileges, TokenRestrictedSids, TokenUser,
        LUID_AND_ATTRIBUTES, PSID, SID_AND_ATTRIBUTES, TOKEN_GROUPS, TOKEN_MANDATORY_LABEL,
        TOKEN_OWNER, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows::Win32::System::Threading::{
        GetCurrentThread, OpenProcess, OpenThreadToken, TerminateProcess, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    use windows::Win32::UI::Shell::CommandLineToArgvW;
    use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

    const LONG: Duration = Duration::from_secs(30);

    fn args(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    /// Not skipped without them: nobody would see that nothing was tested.
    fn assert_admin() {
        assert!(
            launcher::is_admin(),
            "Only a program with admin rights can start one as another user. \
             Run this test in a terminal that was opened as administrator."
        );
    }

    fn sleeper(job: &Job) -> Started {
        assert_admin();
        let ping = paths::system().join("ping.exe");
        start(&ping, &args(&["-n", "60", "127.0.0.1"]), &[], None, job).unwrap()
    }

    #[test]
    fn windows_reads_the_arguments_as_they_were() {
        let exe = Path::new(r"C:\RGB Studio\player.exe");
        let mut given = args(&["", "a b", r#"q"\"#, r"C:\my dir\\", "ü", r#"\\"\ x\"#]);
        given.push(OsString::from_wide(&[0x61, 0x20, 0xd800])); // not valid Unicode
        let line = HSTRING::from(command_line(exe, &given).as_os_str());
        let mut count = 0;
        // SAFETY: the texts are copied before they are freed.
        let read: Vec<OsString> = unsafe {
            let texts = CommandLineToArgvW(&line, &mut count);
            assert!(!texts.is_null());
            let all = std::slice::from_raw_parts(texts, count as usize);
            let copy = |text: &PWSTR| OsString::from_wide(text.as_wide());
            let read = all.iter().map(copy).collect();
            LocalFree(Some(HLOCAL(texts.cast())));
            read
        };
        assert_eq!(read[0], exe);
        assert_eq!(read[1..], given);
    }

    #[tokio::test]
    async fn a_program_started_for_the_user_is_not_admin() {
        assert_admin();
        let t = TestDir::new();
        let log = t.0.join("groups ü.txt");
        let job = Job::new().unwrap();
        let whoami = paths::system().join("whoami.exe");
        for _ in 0..2 {
            let mut started = start(&whoami, &args(&["/groups"]), &[], Some(&log), &job).unwrap();
            let code = timeout(LONG, started.wait()).await.unwrap();
            assert_eq!(code, Some(0));
        }
        let said = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
        println!("{said}");
        // Medium, not high. And only the last run is there.
        assert_eq!(said.matches("S-1-16-8192").count(), 1);
        assert!(!said.contains("S-1-16-12288"));
    }

    /// Not one of the tests: `what_was_opened_goes_on_without_us` runs it as a
    /// program of its own.
    #[test]
    #[ignore = "only a part of another test"]
    fn opens_something_and_ends() {
        let Some(said) = std::env::var_os("RGB_STUDIO_TEST_OPENS") else {
            return;
        };
        let script = format!(
            "[IO.File]::WriteAllText('{}', \"$PID $(whoami /groups)\"); Start-Sleep 60",
            Path::new(&said).display()
        );
        open(
            &paths::powershell(),
            &args(&["-NoProfile", "-Command", &script]),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn what_was_opened_goes_on_without_us() {
        assert_admin();
        let t = TestDir::new();
        let said = t.0.join("said.txt");
        let us = std::env::current_exe().unwrap();
        let name = "desktop_user::windows_tests::opens_something_and_ends";
        let done = quiet(us)
            .args([name, "--exact", "--ignored", "--nocapture"])
            .env("RGB_STUDIO_TEST_OPENS", &said)
            .output()
            .unwrap();
        let printed = String::from_utf8_lossy(&done.stdout);
        assert!(done.status.success(), "{printed}");
        assert!(printed.contains("1 passed"), "{printed}");

        let end = Instant::now() + LONG;
        let (id, groups) = loop {
            let said = std::fs::read_to_string(&said).unwrap_or_default();
            if let Some((id, groups)) = said.split_once(' ') {
                break (id.parse::<u32>().unwrap(), groups.to_string());
            }
            assert!(Instant::now() < end, "it has said nothing");
            sleep(Duration::from_millis(100)).await;
        };
        // SAFETY: the handle is only ours.
        let opened = unsafe {
            let rights = PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
            let opened = OpenProcess(rights, false, id).expect("it ended with us");
            OwnedHandle::from_raw_handle(opened.0)
        };
        let ended = ends(&opened, 1000);
        // SAFETY: the handle is open.
        let _ = unsafe { TerminateProcess(HANDLE(opened.as_raw_handle()), 0) };
        assert!(!ended, "it ended with us");
        // Medium, not high.
        assert!(groups.contains("S-1-16-8192"), "{groups}");
        assert!(!groups.contains("S-1-16-12288"), "{groups}");
    }

    /// Reads until this was said, or to the end.
    fn hear(said: &mut impl Read, until: &str) -> String {
        let (mut all, mut some) = (Vec::new(), [0; 512]);
        loop {
            let read = said.read(&mut some).unwrap();
            all.extend(&some[..read]);
            let text = String::from_utf8_lossy(&all);
            if read == 0 || text.contains(until) {
                return text.into_owned();
            }
        }
    }

    #[tokio::test]
    async fn a_program_answers_until_we_stop_talking() {
        assert_admin();
        let job = Job::new().unwrap();
        // It does what it reads, line by line.
        let cmd = paths::system().join("cmd.exe");
        let env = [("RGB_STUDIO_TEST".into(), "ours".into())];
        let talk = || start_to_talk(&cmd, &args(&["/d", "/q"]), &env, &job).unwrap();
        let (mut one, mut one_talk) = talk();
        // Neither another one nor a program that is started otherwise keeps the
        // talk going.
        let (mut two, two_talk) = talk();
        let mut other = quiet(paths::system().join("ping.exe"));
        other.args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null());
        let mut other = other.spawn().unwrap();

        writeln!(one_talk.tell, "echo it is %RGB_STUDIO_TEST%\r").unwrap();
        let said = hear(&mut one_talk.said, "it is ours");
        assert!(said.contains("it is ours"), "{said}");
        // Medium, not high.
        writeln!(one_talk.tell, "whoami /groups & echo that was all\r").unwrap();
        let said = hear(&mut one_talk.said, "that was all");
        println!("{said}");
        assert!(said.contains("S-1-16-8192") && !said.contains("S-1-16-12288"));
        let early = timeout(Duration::from_millis(300), one.wait()).await;
        assert!(early.is_err(), "ended with {early:?}");

        drop(one_talk.tell);
        timeout(LONG, one.wait()).await.expect("still running");
        // On another thread, as reading can't be given up.
        let (tell, ended) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            hear(&mut one_talk.said, "\0");
            let _ = tell.send(());
        });
        timeout(LONG, ended).await.expect("it goes on").unwrap();
        let early = timeout(Duration::from_millis(300), two.wait()).await;
        assert!(early.is_err(), "ended with {early:?}");
        drop(two_talk);
        timeout(LONG, two.wait()).await.expect("still running");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[test]
    fn our_variables_are_put_among_the_users() {
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let block = |users: &[&str], ours: &[&str]| {
            let list = |all: &[&str]| all.iter().map(|text| wide(text)).collect();
            String::from_utf16(&process::environment_block(list(users), list(ours))).unwrap()
        };
        let users = [
            r"=C:=C:\x",
            "AB=1",
            "a_b=2",
            "Path=p;q=r",
            "TEMP=t",
            "windir=w",
        ];
        let same = "=C:=C:\\x\0AB=1\0a_b=2\0Path=p;q=r\0TEMP=t\0windir=w\0\0";
        assert_eq!(block(&users, &[]), same);
        assert_eq!(
            block(&users, &["temp=T", "a=0", "ZULU=", "PATH2=z", "temp=again"]),
            "=C:=C:\\x\0a=0\0AB=1\0a_b=2\0Path=p;q=r\0PATH2=z\0temp=again\0windir=w\0ZULU=\0\0"
        );
    }

    #[test]
    fn a_variable_that_would_become_another_is_refused() {
        let job = Job::new().unwrap();
        let whoami = paths::system().join("whoami.exe");
        for (name, value) in [("", "x"), ("A=B", "x"), ("A", "x\0PATH=y"), ("A\0B", "x")] {
            match start(&whoami, &[], &[(name.into(), value.into())], None, &job) {
                Err(StartError::Failed(e)) => assert!(e.starts_with("no variable can be"), "{e}"),
                other => panic!("{name:?}: {:?}", other.map(|_| ())),
            }
        }
    }

    #[tokio::test]
    async fn it_has_the_users_variables_and_ours() {
        assert_admin();
        let t = TestDir::new();
        let job = Job::new().unwrap();
        let cmd = paths::system().join("cmd.exe");
        let mut said = Vec::new();
        let ours = [("RGB_STUDIO_TEST", "a b=c"), ("tEmP", r"C:\ours")];
        let ours = ours.map(|(name, value)| (name.into(), value.into()));
        for (log, env) in [("without.txt", &[][..]), ("with.txt", &ours[..])] {
            let log = t.0.join(log);
            let set = args(&["/d", "/c", "set"]);
            let mut started = start(&cmd, &set, env, Some(&log), &job).unwrap();
            assert_eq!(timeout(LONG, started.wait()).await.unwrap(), Some(0));
            let log = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
            said.push(log.lines().map(String::from).collect::<Vec<_>>());
        }
        let is_temp = |line: &&String| line.to_uppercase().starts_with("TEMP=");
        let (without, with) = (&said[0], &said[1]);
        assert_eq!(without.iter().filter(is_temp).count(), 1, "{without:?}");
        let temp: Vec<_> = with.iter().filter(is_temp).collect();
        assert_eq!(temp, [r"tEmP=C:\ours"]);
        assert!(with.iter().any(|line| line == "RGB_STUDIO_TEST=a b=c"));
        // All others are as they were.
        for line in without.iter().filter(|line| !is_temp(line)) {
            assert!(with.contains(line), "{line} is missing");
        }
        assert_eq!(with.len(), without.len() + 1);
        assert!(with.iter().any(|line| line.starts_with("USERPROFILE=")));
    }

    #[test]
    fn the_folder_of_the_desktops_user_is_known() {
        // The same user as ours, where this runs.
        assert_eq!(local_app_data().unwrap(), paths::local());
    }

    #[tokio::test]
    async fn it_ends_with_the_desktop() {
        let job = Job::new().unwrap();
        // It is Explorer here.
        let mut explorer = sleeper(&job);
        assert!(explorer.id() > 0);
        let start = || {
            let mut desktop = process::desktop().unwrap();
            // SAFETY: the handle is only ours.
            desktop.explorer = unsafe {
                let process = OpenProcess(PROCESS_SYNCHRONIZE, false, explorer.id()).unwrap();
                OwnedHandle::from_raw_handle(process.0)
            };
            let ping = paths::system().join("ping.exe");
            let args = args(&["-n", "60", "127.0.0.1"]);
            process::start_at(Ok(desktop), &ping, &args, &[], Streams::Nothing, &job).unwrap()
        };
        let (mut one, mut two) = (start(), start());
        one.kill();
        timeout(LONG, one.wait()).await.unwrap();
        assert!(!one.desktop_ended());
        let early = timeout(Duration::from_millis(300), two.wait()).await;
        assert!(early.is_err(), "ended with {early:?}");

        explorer.kill();
        timeout(LONG, two.wait()).await.expect("still running");
        assert!(two.desktop_ended() && !one.desktop_ended());
    }

    #[tokio::test]
    async fn it_ends_with_the_job() {
        let job = Job::new().unwrap();
        // As in the app, where OpenRGB and others are in it already.
        let mut helper = quiet(paths::system().join("ping.exe"));
        helper.args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null());
        let mut helper = helper.spawn().unwrap();
        job.add(&helper);
        let (mut one, mut two) = (sleeper(&job), sleeper(&job));
        for started in [&mut one, &mut two] {
            let early = timeout(Duration::from_millis(300), started.wait()).await;
            assert!(early.is_err(), "ended with {early:?}");
        }

        drop(job);
        for started in [&mut one, &mut two] {
            timeout(LONG, started.wait()).await.expect("still running");
        }
        helper.wait().unwrap();
    }

    /// A program that has started another one, and that one.
    struct Family {
        dir: TestDir,
        first: Started,
        child: OwnedHandle,
    }

    impl Family {
        async fn start(job: &Job) -> Family {
            assert_admin();
            let dir = TestDir::new();
            let log = dir.0.join("log.txt");
            let script = format!(
                "(Start-Process ping '-n 60 127.0.0.1' -NoNewWindow -PassThru).Id; \
                 while (-not (Test-Path '{}')) {{ Start-Sleep -Milliseconds 50 }}",
                dir.0.join("end").display()
            );
            let args = args(&["-NoProfile", "-Command", &script]);
            let first = start(&paths::powershell(), &args, &[], Some(&log), job).unwrap();
            let end = Instant::now() + LONG;
            let id = loop {
                // Ping writes there too, in the language and the code page of the
                // console.
                let said = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
                let id = said.lines().find_map(|line| line.trim().parse().ok());
                if let (Some(id), true) = (id, said.ends_with('\n')) {
                    break id;
                }
                assert!(Instant::now() < end, "no child: {said}");
                sleep(Duration::from_millis(50)).await;
            };
            // SAFETY: the handle is only ours.
            let child = unsafe {
                let child = OpenProcess(PROCESS_SYNCHRONIZE, false, id).unwrap();
                OwnedHandle::from_raw_handle(child.0)
            };
            let family = Family { dir, first, child };
            assert!(!ends(&family.child, 300), "the child has ended by itself");
            family
        }
    }

    /// Whether a process ends within so many milliseconds.
    fn ends(process: &OwnedHandle, limit: u32) -> bool {
        // SAFETY: the handle is open.
        let waited = unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), limit) };
        assert!(waited == WAIT_OBJECT_0 || waited == WAIT_TIMEOUT);
        waited == WAIT_OBJECT_0
    }

    #[tokio::test]
    async fn what_it_started_ends_when_it_is_killed() {
        let job = Job::new().unwrap();
        let mut family = Family::start(&job).await;
        family.first.kill();
        timeout(LONG, family.first.wait()).await.unwrap();
        assert!(ends(&family.child, 10_000), "the child still runs");
    }

    #[tokio::test]
    async fn what_it_started_ends_when_it_is_dropped() {
        let job = Job::new().unwrap();
        let Family { dir, first, child } = Family::start(&job).await;
        drop(first);
        assert!(ends(&child, 10_000), "the child still runs");
        drop(dir);
    }

    #[tokio::test]
    async fn what_it_started_ends_when_it_ends_by_itself() {
        let job = Job::new().unwrap();
        let mut family = Family::start(&job).await;
        std::fs::write(family.dir.0.join("end"), "").unwrap();
        let code = timeout(LONG, family.first.wait()).await.unwrap();
        assert_eq!(code, Some(0));
        assert!(ends(&family.child, 10_000), "the child still runs");
    }

    #[test]
    fn a_command_line_that_is_too_long_says_so() {
        let job = Job::new().unwrap();
        let whoami = paths::system().join("whoami.exe");
        let start = |length: usize| {
            let short = command_line(&whoami, &[]).len() + 1;
            let args = args(&[&"x".repeat(length - short)]);
            start(&whoami, &args, &[], None, &job)
        };
        assert_admin();
        start(1024).unwrap();
        match start(1025) {
            Err(StartError::Failed(e)) => assert!(e.contains("has 1025 characters"), "{e}"),
            other => panic!("{:?}", other.map(|_| ())),
        }
    }

    #[tokio::test]
    async fn a_log_that_cannot_be_written_is_told() {
        assert_admin();
        let t = TestDir::new();
        let job = Job::new().unwrap();
        let whoami = paths::system().join("whoami.exe");
        let start = |log: &Path| start(&whoami, &[], &[], Some(log), &job).unwrap();
        assert_eq!(start(&t.0.join("log.txt")).log_error, None);
        let mut started = start(&t.0.join("missing").join("log.txt"));
        assert!(started.log_error.is_some());
        assert_eq!(timeout(LONG, started.wait()).await.unwrap(), Some(0));
    }

    /// Whether this thread has other rights than the program.
    fn has_borrowed_rights() -> bool {
        let mut token = HANDLE::default();
        // SAFETY: only asks, and the handle is only ours.
        unsafe {
            let borrowed = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
            if borrowed.is_ok() {
                drop(OwnedHandle::from_raw_handle(token.0));
            }
            borrowed.is_ok()
        }
    }

    /// Such as S-1-5-32-544.
    ///
    /// # Safety
    /// The SID has to be valid.
    unsafe fn text_of(sid: PSID) -> String {
        let first = (*GetSidIdentifierAuthority(sid)).Value[5];
        let parts = 0..u32::from(*GetSidSubAuthorityCount(sid));
        let parts = parts.map(|n| format!("-{}", *GetSidSubAuthority(sid, n)));
        format!("S-1-{first}{}", parts.collect::<String>())
    }

    /// What decides on the rights of this thread, for people to read. If Windows
    /// refuses an answer, the error is in the text, and the others are there.
    fn rights_of_this_thread() -> String {
        // More than any of these answers needs.
        type Room = [u64; 2048];
        let mut token = HANDLE::default();
        // SAFETY: the handle is only ours.
        let token = unsafe {
            match OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token) {
                Ok(()) => OwnedHandle::from_raw_handle(token.0),
                Err(e) => return format!("the thread has no token: {e}\n"),
            }
        };
        let number = |name: &str, what| {
            let mut answer = 0u32;
            // SAFETY: both that are asked for are one number of 32 bits.
            match unsafe { process::ask(&token, what, &mut answer) } {
                Ok(()) => format!("{name}: {answer}\n"),
                Err(e) => format!("{name}: {e}\n"),
            }
        };
        let list = |name: &str, what, read: &dyn Fn(*const c_void) -> String| {
            let mut room: Room = [0; 2048];
            // SAFETY: these take any buffer that is large enough.
            match unsafe { process::ask(&token, what, &mut room) } {
                Ok(()) => format!("{name}: {}\n", read(room.as_ptr().cast())),
                Err(e) => format!("{name}: {e}\n"),
            }
        };
        // SAFETY: for this and the next ones, Windows has put that structure there,
        // with as many entries as it says, and the buffer is aligned for it.
        let label =
            |at: *const c_void| unsafe { text_of((*at.cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid) };
        let user = |at: *const c_void| unsafe { text_of((*at.cast::<TOKEN_USER>()).User.Sid) };
        let owner = |at: *const c_void| unsafe { text_of((*at.cast::<TOKEN_OWNER>()).Owner) };
        let groups = |at: *const c_void| unsafe {
            let all = at.cast::<TOKEN_GROUPS>();
            let first = (&raw const (*all).Groups).cast::<SID_AND_ATTRIBUTES>();
            let all = std::slice::from_raw_parts(first, (*all).GroupCount as usize);
            let one = |group: &SID_AND_ATTRIBUTES| {
                let state = match group.Attributes & 0x14 {
                    0x04 => "enabled",
                    0x10 => "deny only",
                    0 => "off",
                    _ => "enabled and deny only",
                };
                format!("\n  {} is {state}", text_of(group.Sid))
            };
            all.iter().map(one).collect::<String>()
        };
        let privileges = |at: *const c_void| unsafe {
            let all = at.cast::<TOKEN_PRIVILEGES>();
            let first = (&raw const (*all).Privileges).cast::<LUID_AND_ATTRIBUTES>();
            let all = std::slice::from_raw_parts(first, (*all).PrivilegeCount as usize);
            let one = |one: &LUID_AND_ATTRIBUTES| {
                let (mut name, mut size) = ([0u16; 64], 64);
                let into = Some(PWSTR(name.as_mut_ptr()));
                let name = match LookupPrivilegeNameW(None, &one.Luid, into, &mut size) {
                    Ok(()) => String::from_utf16_lossy(&name[..size as usize]),
                    Err(e) => format!("number {}: {e}", one.Luid.LowPart),
                };
                format!("\n  {name}, {:#x}", one.Attributes.0)
            };
            all.iter().map(one).collect::<String>()
        };
        [
            number("impersonation level", TokenImpersonationLevel),
            number("elevated", TokenElevation),
            list("integrity", TokenIntegrityLevel, &label),
            list("user", TokenUser, &user),
            list("owner of what it makes", TokenOwner, &owner),
            list("groups", TokenGroups, &groups),
            list("restricting SIDs", TokenRestrictedSids, &groups),
            list("privileges", TokenPrivileges, &privileges),
        ]
        .concat()
    }

    #[test]
    fn the_borrowed_rights_are_no_admins() {
        let user = process::User(Arc::new(process::desktop().unwrap().token));
        let rights = user.with_rights(rights_of_this_thread).unwrap();
        println!("{rights}");
        for expected in [
            "elevated: 0\n",
            "integrity: S-1-16-8192\n",
            "groups: \n",
            "privileges: \n",
        ] {
            assert!(rights.contains(expected), "{expected}{rights}");
        }
        let admins = rights.lines().find(|l| l.contains(" S-1-5-32-544 "));
        assert!(
            admins.is_none_or(|l| l.ends_with(" is deny only")),
            "{rights}"
        );
        for name in ["SeBackup", "SeRestore", "SeTakeOwnership", "SeDebug"] {
            assert!(!rights.contains(name), "{name}\n{rights}");
        }
    }

    #[test]
    fn a_thread_has_its_own_rights_again() {
        let user = process::User(Arc::new(process::desktop().unwrap().token));
        assert!(!has_borrowed_rights());
        assert!(user.with_rights(has_borrowed_rights).unwrap());
        assert!(!has_borrowed_rights());
        let fault = AssertUnwindSafe(|| user.with_rights(|| panic!("as planned")));
        assert!(catch_unwind(fault).is_err());
        assert!(!has_borrowed_rights());
    }

    /// What a program of Windows prints.
    fn said_by(program: &str, args: &[&str]) -> String {
        let done = quiet(paths::system().join(program)).args(args).output();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
        match done {
            Ok(done) => text(&done.stdout) + &text(&done.stderr),
            Err(e) => format!("{program}: {e}"),
        }
    }

    /// Only with .NET: which modules it finds depends on what has started us.
    fn powershell(script: &str) -> String {
        let args = ["-NoProfile", "-NonInteractive", "-Command", script];
        said_by(r"WindowsPowerShell\v1.0\powershell.exe", &args)
    }

    /// Its owner and who has access to it, as Windows writes that in short.
    fn access_to(path: &Path) -> String {
        let access = powershell(&format!(
            "[IO.File]::GetAccessControl('{}').GetSecurityDescriptorSddlForm('Owner, Access')",
            path.display()
        ));
        println!("{}: {access}", path.display());
        access
    }

    /// Prints what tells the borrowed rights from the folder's: what they allow
    /// there, what those of Explorer do as they are, and a program that was started
    /// for the user.
    async fn print_who_may(folder: &Path, file: &Path, job: &Job) {
        let tries = |whose: &str, token| {
            let new = folder.join("tried.txt");
            let tried = process::User(Arc::new(token)).with_rights(|| {
                println!("{whose}\n{}", rights_of_this_thread());
                println!("reading: {:?}", File::open(file));
                println!("writing: {:?}", File::options().write(true).open(file));
                println!("a new one: {:?}", File::create_new(&new));
            });
            println!("{whose}: borrowed {tried:?}");
            let _ = std::fs::remove_file(new);
        };
        match process::desktop() {
            Ok(desktop) => {
                println!("Explorer's rights were lowered: {}", desktop.lowered);
                tries("THE BORROWED RIGHTS", desktop.token);
                match process::token_of(&desktop.explorer) {
                    Ok(token) => tries("EXPLORER'S OWN", token),
                    Err(e) => println!("EXPLORER'S OWN: {e}"),
                }
            }
            Err(e) => println!("no desktop: {e:?}"),
        }

        let theirs = folder.join("theirs.txt");
        let (cmd, dir) = (paths::system().join("cmd.exe"), TestDir::new());
        let said = dir.0.join("said.txt");
        let script = format!("whoami /all & echo x > {}", theirs.display());
        let args = args(&["/d", "/c", &script]);
        match start(&cmd, &args, &[], Some(&said), job) {
            Ok(mut started) => {
                let code = timeout(LONG, started.wait()).await;
                println!("A PROGRAM: {code:?}, a new one: {}", theirs.exists());
                println!("its log: {:?}", started.log_error);
            }
            Err(e) => println!("A PROGRAM: {e:?}"),
        }
        let said = std::fs::read(&said).map(|said| String::from_utf8_lossy(&said).into_owned());
        println!("{}", said.unwrap_or_else(|e| e.to_string()));
    }

    #[tokio::test]
    async fn a_log_is_only_made_where_the_user_may() {
        assert_admin();
        let t = TestDir::new();
        let (log, new) = (t.0.join("log.txt"), t.0.join("new.txt"));
        println!("as it was made until now:");
        let folder = t.0.to_string_lossy();
        let args = ["/inheritance:r", "/grant:r", "*S-1-5-32-544:(OI)(CI)F"];
        println!(
            "{}",
            said_by("icacls.exe", &[&[&*folder], &args[..]].concat())
        );
        std::fs::write(&log, "").unwrap();
        access_to(&t.0);
        access_to(&log);
        std::fs::remove_file(&log).unwrap();

        let job = Job::new().unwrap();
        // The whole list, as an entry of the user's own could stay otherwise.
        let done = powershell(&format!(
            "$list = [Security.AccessControl.DirectorySecurity]::new(); \
             $list.SetSecurityDescriptorSddlForm('D:P(A;OICI;FA;;;BA)', 'Access'); \
             [IO.Directory]::SetAccessControl('{folder}', $list)"
        ));
        println!("now: {done}");
        std::fs::write(&log, "kept").unwrap();
        for path in [&t.0, &log] {
            let access = access_to(path);
            let list = access.split_once("D:").map_or("", |(_, list)| list);
            let entries: Vec<_> = list.split('(').skip(1).collect();
            if entries.len() != 1 || !entries[0].ends_with(";FA;;;BA)") {
                print_who_may(&t.0, &log, &job).await;
                panic!("others have access too: {access}");
            }
        }

        let mut refused = true;
        let whoami = paths::system().join("whoami.exe");
        for log in [&log, &new] {
            let mut started = start(&whoami, &[], &[], Some(log), &job).unwrap();
            println!("{}: {:?}", log.display(), started.log_error);
            refused &= started.log_error.is_some();
            assert_eq!(timeout(LONG, started.wait()).await.unwrap(), Some(0));
        }
        let kept = std::fs::read_to_string(&log).unwrap();
        let made = new.exists();
        if !refused || kept != "kept" || made {
            access_to(&log);
            access_to(&new);
            print_who_may(&t.0, &log, &job).await;
        }
        assert!(refused);
        assert_eq!(kept, "kept");
        assert!(!made);
    }

    #[tokio::test]
    async fn a_log_stays_short_while_its_program_runs() {
        assert_admin();
        let t = TestDir::new();
        let (log, long) = (t.0.join("log.txt"), t.0.join("long.txt"));
        std::fs::write(&long, "It goes on and on.\r\n".repeat(100_000)).unwrap();
        let script = format!(
            "type {} & ping -n 4 127.0.0.1 >nul & echo Error: the end",
            long.display()
        );
        let job = Job::new().unwrap();
        let cmd = paths::system().join("cmd.exe");
        let args = args(&["/d", "/c", &script]);
        let mut started = start(&cmd, &args, &[], Some(&log), &job).unwrap();
        assert_eq!(timeout(LONG, started.wait()).await.unwrap(), Some(0));
        let said = std::fs::read_to_string(&log).unwrap();
        assert!(said.len() as u64 <= LOG_LIMIT, "{}", said.len());
        assert!(said.trim_end().ends_with("Error: the end"));
    }

    #[test]
    fn it_tells_whether_explorer_has_admin_rights() {
        let mut explorer = 0;
        // SAFETY: only asks, and the handle is only ours.
        let explorer = unsafe {
            GetWindowThreadProcessId(GetShellWindow(), Some(&mut explorer));
            let explorer = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, explorer);
            OwnedHandle::from_raw_handle(explorer.unwrap().0)
        };
        let admin = launcher::has_admin_rights(HANDLE(explorer.as_raw_handle()));
        println!("Explorer has admin rights: {admin}");
        let job = Job::new().unwrap();
        assert_eq!(sleeper(&job).lowered, admin);
    }
}
