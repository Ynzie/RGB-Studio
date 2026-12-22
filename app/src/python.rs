//! Picks a Python interpreter that actually has a driver's libraries installed.
//!
//! Plain `py` follows whatever Python was installed last (a new 3.15 silently
//! took over and broke both drivers, whose packages live in 3.12). Instead we
//! probe the installed versions and use the first one where the driver's
//! imports succeed.

use crate::job::{self, Job};
use crate::paths::Paths;
use rgb_core::driver::{self, DriverSpec};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// A program and the arguments that pick the version.
pub type Candidate = (&'static str, &'static [&'static str]);

pub const CANDIDATES: &[Candidate] = &[
    ("py", &["-3.12"]),
    ("py", &["-3.13"]),
    ("py", &["-3.11"]),
    ("py", &["-3.14"]),
    ("py", &[]),
    ("python", &[]),
];

/// How long one of them may take to import the packages.
pub const PROBE_LIMIT: Duration = Duration::from_secs(15);

/// Before looking again after none was right: the packages may be installed by
/// then, and a broken driver asks every few seconds.
const RETRY: Duration = Duration::from_secs(60);

struct Found {
    candidate: Candidate,
    /// When it was only a guess, which doesn't hold for long.
    guessed: Option<Instant>,
}

/// One answer per list of packages. Whoever asks for the same list meanwhile
/// waits for it, others don't.
type Answers = Mutex<HashMap<String, Arc<Mutex<Option<Found>>>>>;

pub struct Python<P> {
    candidates: &'static [Candidate],
    probe: P,
    answers: Answers,
    retry: Duration,
}

impl<P: Fn(Candidate, &str) -> bool> Python<P> {
    /// `probe` tells whether a Python can import the packages.
    pub fn new(candidates: &'static [Candidate], probe: P) -> Python<P> {
        Python {
            candidates,
            probe,
            answers: Mutex::default(),
            retry: RETRY,
        }
    }

    /// The Python for these packages, e.g. `usb, libusb_package, PIL`. Can take
    /// a minute and more the first time.
    pub fn with(&self, imports: &str) -> Candidate {
        let answer = {
            let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
            answers.entry(imports.into()).or_default().clone()
        };
        let mut answer = answer.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = &*answer {
            if found.guessed.is_none_or(|at| at.elapsed() < self.retry) {
                return found.candidate;
            }
        }
        let mut all = self.candidates.iter().copied();
        let right = all.find(|c| (self.probe)(*c, imports));
        // Nothing has the packages yet: fall back to the first candidate (3.12)
        // rather than plain `py`. That way the driver's own pip auto-install
        // runs under a Python that actually has wheels - not a bleeding-edge
        // one that tries (and fails) to compile from source.
        let found = answer.insert(Found {
            candidate: right.unwrap_or(self.candidates[0]),
            guessed: right.is_none().then(Instant::now),
        });
        found.candidate
    }
}

/// Whether this Python has the packages. Blocks for up to `PROBE_LIMIT`.
pub fn has_packages((program, args): Candidate, imports: &str, job: &Job) -> bool {
    let mut command = job::quiet(program);
    command
        .args(args)
        .args(["-c", &format!("import {imports}")]);
    job::output(command, Some(job), PROBE_LIMIT).is_ok_and(|done| done.status.success())
}

/// How to start one of the drivers.
pub fn driver<P: Fn(Candidate, &str) -> bool>(
    label: &'static str,
    paths: &Paths,
    python: &Python<P>,
) -> Result<DriverSpec, String> {
    let (script, imports, missing) = match label {
        driver::KRAKEN => (
            "kraken/nzxt_kraken.py",
            "usb, libusb_package, PIL",
            "Kraken driver not found (kraken/nzxt_kraken.py missing).",
        ),
        driver::KEYBOARD => ("kraken/monsgeek_he.py", "hid", "monsgeek_he.py not found"),
        // The mouse driver talks HID++ through hidapi.
        _ => (
            "peripherals/logi_hidpp.py",
            "hid",
            "Peripheral driver missing (peripherals/logi_hidpp.py).",
        ),
    };
    let script = paths.bundled(script).ok_or(missing)?;
    let (program, args) = python.with(imports);
    let mut args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    args.extend([script.to_string_lossy().into_owned(), "serve".into()]);
    Ok(DriverSpec {
        label,
        program: program.into(),
        args,
        by_rid: label == driver::KEYBOARD,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const LIST: &[Candidate] = &[("py", &["-3.12"]), ("py", &["-3.13"]), ("python", &[])];

    #[test]
    fn the_first_python_with_the_packages_is_used_and_remembered() {
        let asked = AtomicUsize::new(0);
        let python = Python::new(LIST, |(_, args), imports| {
            asked.fetch_add(1, Ordering::Relaxed);
            *args == ["-3.13"] && imports == "hid"
        });
        for _ in 0..3 {
            assert_eq!(python.with("hid"), LIST[1]);
        }
        assert_eq!(asked.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn without_the_packages_the_first_one_is_the_guess_but_not_for_long() {
        let asked = AtomicUsize::new(0);
        let mut python = Python::new(LIST, |_, _| {
            // installed after the first look at all three
            asked.fetch_add(1, Ordering::Relaxed) > LIST.len()
        });
        assert_eq!(python.with("hid"), LIST[0]);
        assert_eq!(python.with("hid"), LIST[0]);
        assert_eq!(asked.load(Ordering::Relaxed), LIST.len());
        python.retry = Duration::ZERO;
        assert_eq!(python.with("hid"), LIST[1]);
        assert_eq!(python.with("hid"), LIST[1]);
        assert_eq!(asked.load(Ordering::Relaxed), LIST.len() + 2);
    }

    #[test]
    fn each_list_of_packages_has_its_own_answer() {
        let python = Python::new(LIST, |(program, _), imports| {
            (imports == "hid") == (program == "python")
        });
        assert_eq!(python.with("hid"), LIST[2]);
        assert_eq!(python.with("usb"), LIST[0]);
        assert_eq!(python.with("hid"), LIST[2]);
    }

    #[test]
    fn each_driver_gets_its_script_and_python() {
        let t = TestDir::new();
        let paths = Paths::new(t.0.join("RGB Studio.exe"));
        let python = Python::new(LIST, |(_, args), imports| {
            (*args == ["-3.13"]) == (imports == "hid")
        });
        let missing = |label| driver(label, &paths, &python).err().unwrap();
        assert_eq!(
            missing(driver::KRAKEN),
            "Kraken driver not found (kraken/nzxt_kraken.py missing)."
        );
        assert_eq!(missing(driver::KEYBOARD), "monsgeek_he.py not found");
        assert_eq!(
            missing(driver::MOUSE),
            "Peripheral driver missing (peripherals/logi_hidpp.py)."
        );
        for (label, script, version) in [
            (driver::KRAKEN, "kraken/nzxt_kraken.py", "-3.12"),
            (driver::KEYBOARD, "kraken/monsgeek_he.py", "-3.13"),
            (driver::MOUSE, "peripherals/logi_hidpp.py", "-3.13"),
        ] {
            let script = t.file(&format!("resources/{script}"));
            let spec = driver(label, &paths, &python).unwrap();
            assert_eq!(spec.label, label);
            assert_eq!(spec.program.to_string_lossy(), "py");
            assert_eq!(spec.args, [version, &script.to_string_lossy(), "serve"]);
            assert_eq!(spec.by_rid, label == driver::KEYBOARD);
        }
    }
}
