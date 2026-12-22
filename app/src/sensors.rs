//! What the LCD overlay shows about the PC: CPU and GPU temperatures, and the
//! clock in the user's Windows format.
//!
//! A PowerShell helper (bin\sensors.ps1) streams {cpu,gpu} JSON lines using
//! LibreHardwareMonitor (run tools\update-lhm.ps1 once) with nvidia-smi as the
//! fallback.

use crate::job::{self, Job};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::io::{AsyncBufReadExt, BufReader};

/// °C of the CPU and the GPU.
type Temperatures = (Option<f64>, Option<f64>);

/// The last reading.
#[derive(Clone, Default)]
pub struct Sensors(Arc<Mutex<Temperatures>>);

impl Sensors {
    /// Never waits for the helper.
    pub fn temperatures(&self) -> Temperatures {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// As the page knows it.
    pub fn to_json(&self) -> Value {
        let (cpu, gpu) = self.temperatures();
        json!({"cpu": cpu, "gpu": gpu})
    }

    /// Runs the helper and takes in its readings until it ends.
    pub async fn follow(
        &self,
        powershell: PathBuf,
        script: &Path,
        job: &Job,
    ) -> Result<(), String> {
        let mut command = tokio::process::Command::from(job::quiet(powershell));
        command
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script)
            .arg("-Loop")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        job.add(&child);
        let Some(stdout) = child.stdout.take() else {
            return Err("no output".into());
        };
        let mut lines = BufReader::new(stdout).split(b'\n');
        while let Ok(Some(line)) = lines.next_segment().await {
            if let Some(reading) = parse(&String::from_utf8_lossy(&line)) {
                *self.0.lock().unwrap_or_else(PoisonError::into_inner) = reading;
            }
        }
        Err("it ended".into())
    }
}

/// None for a line that isn't a reading.
fn parse(line: &str) -> Option<Temperatures> {
    let reading: Value = serde_json::from_str(line.trim()).ok()?;
    let reading = reading.as_object()?;
    let of = |key: &str| reading.get(key).and_then(Value::as_f64);
    Some((of("cpu"), of("gpu")))
}

/// A Windows time format with hours and minutes always as two digits, which is
/// how the overlay has always shown them (`hour: '2-digit'`).
fn two_digits(format: &str) -> String {
    let mut wanted = String::new();
    let mut quoted = false;
    let mut rest = format.chars().peekable();
    while let Some(c) = rest.next() {
        wanted.push(c);
        quoted ^= c == '\'';
        if !quoted && matches!(c, 'h' | 'H' | 'm') {
            // Two or more of a letter count as they are.
            if rest.peek() != Some(&c) {
                wanted.push(c);
            }
            while rest.next_if_eq(&c).is_some() {
                wanted.push(c);
            }
        }
    }
    wanted
}

/// The time and date now, as the user has set them up in Windows.
#[cfg(windows)]
pub fn clock() -> rgb_core::overlay::Clock {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Globalization::{
        GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, DATE_SHORTDATE, LOCALE_SSHORTTIME,
        TIME_FORMAT_FLAGS,
    };
    let text = |buffer: &[u16], length: i32| {
        // The length counts the NUL at the end.
        let length = usize::try_from(length - 1).unwrap_or(0);
        String::from_utf16_lossy(buffer.get(..length).unwrap_or_default())
    };
    let user = PCWSTR::null(); // the user's own format, not a named one
    let mut buffer = [0u16; 128];
    // SAFETY: every call gets the buffer with its length.
    unsafe {
        let length = GetLocaleInfoEx(user, LOCALE_SSHORTTIME, Some(&mut buffer));
        let format = HSTRING::from(two_digits(&text(&buffer, length)));
        let length = GetTimeFormatEx(user, TIME_FORMAT_FLAGS(0), None, &format, Some(&mut buffer));
        let time = text(&buffer, length);
        let none = PCWSTR::null();
        let length = GetDateFormatEx(user, DATE_SHORTDATE, None, none, Some(&mut buffer), none);
        let date = text(&buffer, length);
        rgb_core::overlay::Clock { time, date }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensor_lines() {
        assert_eq!(
            parse(r#"{"cpu":61.5,"gpu":48}"#),
            Some((Some(61.5), Some(48.0)))
        );
        assert_eq!(
            parse(r#" {"gpu":null,"cpu":40} "#),
            Some((Some(40.0), None))
        );
        assert_eq!(parse("WARNING: something"), None);
        assert_eq!(parse("{broken"), None);
    }

    #[test]
    fn hours_always_have_two_digits() {
        for (windows, wanted) in [
            ("h:mm tt", "hh:mm tt"),
            ("HH:mm", "HH:mm"),
            ("H:mm", "HH:mm"),
            ("H.mm", "HH.mm"),
            ("tt h:mm", "tt hh:mm"),
            ("H'h'mm", "HH'h'mm"),
            ("H:m", "HH:mm"),
            ("", ""),
        ] {
            assert_eq!(two_digits(windows), wanted, "{windows}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_clock_has_a_time_and_a_date() {
        let clock = clock();
        let digits = |text: &str| text.chars().filter(char::is_ascii_digit).count();
        assert_eq!(digits(&clock.time), 4, "{clock:?}");
        assert!(digits(&clock.date) >= 4, "{clock:?}");
    }
}
