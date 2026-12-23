//! Helper programs: started without a console window, and ended with the app.
//!
//! They join a job object that Windows closes with our process, whichever way
//! that ends. A helper left behind would keep its device to itself and lock out
//! the next start. The installer and what the user opens must not join it.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// A command that shows no console window.
pub fn quiet(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW.0);
    }
    command
}

/// Runs a helper to its end, or ends it when the time is up. Blocks.
pub fn output(mut command: Command, job: Option<&Job>, limit: Duration) -> io::Result<Output> {
    let end = Instant::now() + limit;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    if let Some(job) = job {
        job.add(&child);
    }
    let stdout = read(child.stdout.take());
    let stderr = read(child.stderr.take());
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "it took too long"));
        }
        thread::sleep(Duration::from_millis(20));
    };
    // Something it started may still hold the pipes, so not for ever.
    let rest = |from: mpsc::Receiver<Vec<u8>>| {
        from.recv_timeout(Duration::from_secs(1))
            .unwrap_or_default()
    };
    Ok(Output {
        status,
        stdout: rest(stdout),
        stderr: rest(stderr),
    })
}

/// Reads on another thread, so that a full pipe never stops the helper.
fn read(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (done, wait) = mpsc::channel();
    if let Some(mut pipe) = pipe {
        thread::spawn(move || {
            let mut all = Vec::new();
            let _ = pipe.read_to_end(&mut all);
            let _ = done.send(all); // fails if nobody waits any more
        });
    }
    wait
}

#[cfg(windows)]
pub use object::{Apart, Job, Process};

#[cfg(windows)]
mod object {
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::sync::{Arc, Mutex, PoisonError, Weak};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// A started process, as std and tokio have it.
    pub trait Process {
        fn handle(&self) -> Option<RawHandle>;
    }

    impl Process for std::process::Child {
        fn handle(&self) -> Option<RawHandle> {
            Some(self.as_raw_handle())
        }
    }

    impl Process for tokio::process::Child {
        fn handle(&self) -> Option<RawHandle> {
            self.raw_handle()
        }
    }

    /// Clones share one job. What is in it ends with the last of them, or with
    /// our process.
    #[derive(Clone)]
    pub struct Job(Arc<Handles>);

    struct Handles {
        job: OwnedHandle,
        /// For what can't be in the job itself. See `add_apart`.
        apart: Mutex<Vec<Arc<OwnedHandle>>>,
    }

    /// The job of one program. It is only borrowed: the `Job` it was made for
    /// has the handle that keeps it.
    #[derive(Clone)]
    pub struct Apart(Weak<OwnedHandle>);

    impl Apart {
        /// Ends the program and everything it has started, without waiting for
        /// that.
        pub fn end(&self) {
            if let Some(job) = self.0.upgrade() {
                // SAFETY: the handle is open. An empty job is fine.
                let _ = unsafe { TerminateJobObject(HANDLE(job.as_raw_handle()), 1) };
            }
        }
    }

    impl Job {
        pub fn new() -> windows::core::Result<Job> {
            Ok(Job(Arc::new(Handles {
                job: new_object()?,
                apart: Mutex::default(),
            })))
        }

        /// Right after starting it. Fails only for one that has ended already.
        pub fn add(&self, process: &impl Process) {
            if let Some(process) = process.handle() {
                let _ = assign(&self.0.job, process);
            }
        }

        /// For a program that Windows has put into a job itself, as it does with
        /// one started for another user. Each gets a new job, and ours can't be
        /// in two of them. So it gets one of its own here, which ends with this.
        pub fn add_apart(&self, process: &impl Process) -> windows::core::Result<Apart> {
            let own = Arc::new(new_object()?);
            if let Some(process) = process.handle() {
                assign(&own, process)?;
            }
            let apart = Apart(Arc::downgrade(&own));
            let mut all = self.0.apart.lock().unwrap_or_else(PoisonError::into_inner);
            all.retain(|job| in_use(job));
            all.push(own);
            Ok(apart)
        }
    }

    /// A job that ends what is in it when its handle is closed.
    fn new_object() -> windows::core::Result<OwnedHandle> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let from: *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION = &limits;
        // SAFETY: the handle is new and only ours, and the size is that of the
        // structure.
        unsafe {
            let handle = CreateJobObjectW(None, None)?;
            let job = OwnedHandle::from_raw_handle(handle.0);
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                from.cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )?;
            Ok(job)
        }
    }

    fn assign(job: &OwnedHandle, process: RawHandle) -> windows::core::Result<()> {
        // SAFETY: both handles are open for as long as they are borrowed.
        unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(process)) }
    }

    /// Whether something still runs in it.
    fn in_use(job: &OwnedHandle) -> bool {
        let mut counts = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let into: *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = &mut counts;
        // SAFETY: the size is that of the structure.
        let asked = unsafe {
            QueryInformationJobObject(
                Some(HANDLE(job.as_raw_handle())),
                JobObjectBasicAccountingInformation,
                into.cast::<c_void>(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                None,
            )
        };
        asked.is_err() || counts.ActiveProcesses > 0
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::job::quiet;
        use crate::paths;
        use std::time::{Duration, Instant};
        use windows::Win32::System::JobObjects::IsProcessInJob;

        fn sleeper() -> std::process::Child {
            let mut command = quiet(paths::system().join("ping.exe"));
            command.args(["-n", "60", "127.0.0.1"]);
            command.stdout(std::process::Stdio::null()).spawn().unwrap()
        }

        fn is_in(child: &std::process::Child, job: &Job) -> bool {
            let mut result = Default::default();
            // SAFETY: both handles are open.
            unsafe {
                IsProcessInJob(
                    HANDLE(child.as_raw_handle()),
                    Some(HANDLE(job.0.job.as_raw_handle())),
                    &mut result,
                )
            }
            .unwrap();
            result.as_bool()
        }

        #[test]
        fn helpers_end_with_the_job_and_others_do_not() {
            let job = Job::new().unwrap();
            let (mut helper, mut other) = (sleeper(), sleeper());
            job.add(&helper);
            assert!(is_in(&helper, &job));
            assert!(!is_in(&other, &job));
            assert!(helper.try_wait().unwrap().is_none());
            drop(job.clone()); // one of two handles
            assert!(helper.try_wait().unwrap().is_none());

            drop(job);
            let end = Instant::now() + Duration::from_secs(10);
            while helper.try_wait().unwrap().is_none() {
                assert!(Instant::now() < end, "still running");
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(other.try_wait().unwrap().is_none());
            other.kill().unwrap();
            other.wait().unwrap();
        }

        #[test]
        fn jobs_of_ended_programs_are_let_go() {
            let job = Job::new().unwrap();
            let apart = || job.0.apart.lock().unwrap().len();
            let (mut first, mut second) = (sleeper(), sleeper());
            job.add_apart(&first).unwrap();
            job.add_apart(&second).unwrap();
            assert_eq!(apart(), 2);
            first.kill().unwrap();
            first.wait().unwrap();
            // The job counts it for a moment longer.
            let its_job = job.0.apart.lock().unwrap()[0].clone();
            let end = Instant::now() + Duration::from_secs(10);
            while in_use(&its_job) {
                assert!(Instant::now() < end, "still in use");
                std::thread::sleep(Duration::from_millis(20));
            }
            drop(its_job);
            let mut third = sleeper();
            job.add_apart(&third).unwrap();
            assert_eq!(apart(), 2);

            drop(job);
            second.wait().unwrap();
            third.wait().unwrap();
        }
    }
}

/// Only Windows has job objects. This one is for the tests elsewhere.
#[cfg(not(windows))]
#[derive(Clone)]
pub struct Job;

#[cfg(not(windows))]
impl Job {
    pub fn add<T>(&self, _process: &T) {}
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = quiet("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn output_of_a_helper() {
        let long = Duration::from_secs(20);
        // more than a pipe holds
        let script = "head -c 300000 /dev/zero; echo why >&2; exit 3";
        let done = output(shell(script), Some(&Job), long).unwrap();
        assert_eq!(done.status.code(), Some(3));
        assert_eq!(done.stdout.len(), 300_000);
        assert_eq!(done.stderr, b"why\n");
        assert!(output(quiet("no-such-program"), None, long).is_err());
    }

    #[test]
    fn a_helper_that_hangs_is_ended() {
        let started = Instant::now();
        let error = output(shell("sleep 30"), None, Duration::from_millis(100)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));
        // and one that leaves something behind doesn't hold us up
        let started = Instant::now();
        output(shell("sleep 30 & echo x"), None, Duration::from_secs(20)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
