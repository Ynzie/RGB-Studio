//! Starting with admin rights, without a prompt each time.
//!
//! RGB Studio must run elevated (RAM / motherboard lighting needs admin). A
//! Windows scheduled task set to "run with highest privileges" can start it
//! elevated WITHOUT a UAC prompt, so:
//!   - Opened normally (not elevated) and our task points at THIS exe:
//!     run the task -> the elevated copy starts, no prompt.
//!   - No task yet / it points somewhere else (first run, moved, other PC):
//!     ask for admin ONCE (UAC); the elevated copy then registers the task.
//!   - The elevated copy keeps the task pointed at itself. The task's logon
//!     trigger is the "Start with Windows" tray option.

use base64::Engine as _;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const TASK: &str = "RGB Studio";
/// How long a click on the app counts, in milliseconds.
const SHOW_FOR: u64 = 120_000;

/// A PowerShell string that stands for exactly this text. PowerShell takes the
/// typographic single quotes for plain ones, so they are doubled as well.
fn quote(text: &str) -> String {
    let mut quoted = String::from("'");
    for c in text.chars() {
        quoted.push(c);
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            quoted.push(c);
        }
    }
    quoted.push('\'');
    quoted
}

/// -EncodedCommand sidesteps every command-line quoting problem.
fn powershell_args(script: &str) -> [String; 4] {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    [
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-EncodedCommand".into(),
        base64::engine::general_purpose::STANDARD.encode(bytes),
    ]
}

/// Makes the task launch this exe (prompt-free launches), with a logon trigger
/// only when "Start with Windows" is on. Prints what it did.
fn task_script(exe: &Path, start_with_windows: bool) -> String {
    let exe = quote(&exe.to_string_lossy());
    let want = if start_with_windows {
        "$true"
    } else {
        "$false"
    };
    [
        format!("$exe = {exe}"),
        format!("$want = {want}"),
        format!("$t = Get-ScheduledTask -TaskName '{TASK}' -ErrorAction SilentlyContinue"),
        "if ($t -and $t.Actions[0].Execute -eq $exe -and $t.Settings.MultipleInstances -eq 'Parallel' -and $t.Settings.Priority -eq 4 -and ((($t.Triggers | Measure-Object).Count -gt 0) -eq $want)) { 'unchanged'; exit }".into(),
        "$u = [Security.Principal.WindowsIdentity]::GetCurrent().Name".into(),
        "$a = New-ScheduledTaskAction -Execute $exe -Argument '--minimized' -WorkingDirectory (Split-Path $exe)".into(),
        "$p = New-ScheduledTaskPrincipal -UserId $u -LogonType Interactive -RunLevel Highest".into(),
        // Parallel: "open the app" must still work while the tray copy runs (the
        // new copy just tells the running one to show its window and exits).
        // Priority 4 = normal; tasks default to below-normal, which can stutter
        // effects.
        "$s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances Parallel -Priority 4".into(),
        format!("$args2 = @{{ TaskName = '{TASK}'; Action = $a; Principal = $p; Settings = $s; Force = $true }}"),
        "if ($want) { $args2.Trigger = New-ScheduledTaskTrigger -AtLogOn -User $u }".into(),
        "Register-ScheduledTask @args2 | Out-Null".into(),
        "if ($want) { 'registered (start with Windows)' } else { 'registered (no auto-start)' }".into(),
    ]
    .join("\n")
}

fn same_path(a: &str, b: &str) -> bool {
    let plain = |path: &str| path.replace('/', "\\").to_lowercase();
    plain(a) == plain(b)
}

/// Milliseconds since 1970.
pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as u64)
}

fn show_flag(data: &Path) -> PathBuf {
    data.join("show-window.flag")
}

/// The task starts the app hidden in the tray; this flag tells that copy the
/// user actually clicked the app, so it should open its window.
fn ask_to_show(data: &Path, now: u64) {
    let _ = fs::create_dir_all(data);
    let _ = fs::write(show_flag(data), now.to_string());
}

/// True (once) if a hand-off in the last 2 minutes asked for the window.
pub fn take_show_request(data: &Path, now: u64) -> bool {
    let flag = show_flag(data);
    let Ok(text) = fs::read_to_string(&flag) else {
        return false;
    };
    let _ = fs::remove_file(&flag);
    let asked = text.trim().parse().unwrap_or(0);
    now.saturating_sub(asked) < SHOW_FOR
}

/// The names among these that Microsoft's WebView2 takes its settings from.
/// Windows doesn't tell upper from lower case in them.
fn webview_settings(names: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let ours = |name: &OsString| {
        let name = name.to_string_lossy().to_ascii_uppercase();
        name.starts_with("WEBVIEW2_")
    };
    names.filter(ours).collect()
}

/// WebView2 loads its program from wherever such a variable says, into our own
/// process. Any program can set one for the user, and the scheduled task passes
/// it on to us, with admin rights. Call this before anything else runs.
#[cfg(windows)]
pub fn forget_webview_settings() {
    for name in webview_settings(std::env::vars_os().map(|(name, _)| name)) {
        std::env::remove_var(name);
    }
}

#[cfg(all(test, windows))]
pub(crate) use elevated::has_admin_rights;
#[cfg(windows)]
pub use elevated::{hand_off, is_admin, sync_task};

#[cfg(windows)]
mod elevated {
    use super::*;
    use crate::job::{self, Job};
    use crate::paths;
    use std::ffi::c_void;
    use std::time::Duration;
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    /// Whether this process has admin rights, by its own token.
    pub fn is_admin() -> bool {
        // SAFETY: takes nothing. This handle doesn't have to be closed.
        has_admin_rights(unsafe { GetCurrentProcess() })
    }

    /// The same for another process. The handle has to be open.
    pub(crate) fn has_admin_rights(process: HANDLE) -> bool {
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = size_of::<TOKEN_ELEVATION>() as u32;
        let into: *mut TOKEN_ELEVATION = &mut elevation;
        // SAFETY: the size is that of the structure, and the token is closed.
        let asked = unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(process, TOKEN_QUERY, &mut token).and_then(|()| {
                let into = Some(into.cast::<c_void>());
                let asked = GetTokenInformation(token, TokenElevation, into, size, &mut size);
                let _ = CloseHandle(token);
                asked
            })
        };
        asked.is_ok() && elevation.TokenIsElevated != 0
    }

    /// The exe our task starts.
    fn task_exe() -> Option<String> {
        let script =
            format!("(Get-ScheduledTask -TaskName '{TASK}' -ErrorAction Stop).Actions[0].Execute");
        let mut command = job::quiet(paths::powershell());
        command.args(powershell_args(&script));
        let done = job::output(command, None, Duration::from_secs(20)).ok()?;
        let text = String::from_utf8_lossy(&done.stdout);
        let exe = text.trim().trim_matches('"');
        (done.status.success() && !exe.is_empty()).then(|| exe.to_string())
    }

    /// Starts the elevated copy, for a process that isn't. This one has to end
    /// then, also if the user says no.
    pub fn hand_off(data: &Path, exe: &Path) {
        ask_to_show(data, now());
        if task_exe().is_some_and(|task| same_path(&task, &exe.to_string_lossy())) {
            let mut command = job::quiet(paths::system().join("schtasks.exe"));
            command.args(["/run", "/tn", TASK]);
            let done = job::output(command, None, Duration::from_secs(20));
            if done.is_ok_and(|done| done.status.success()) {
                return;
            }
            // task broken/disabled: fall through to UAC
        }
        let exe = HSTRING::from(exe);
        // SAFETY: only takes texts that outlive the call.
        unsafe { ShellExecuteW(None, w!("runas"), &exe, None, None, SW_SHOWNORMAL) };
    }

    /// Runs `task_script` for this exe. The answer is for the log.
    pub fn sync_task(exe: &Path, start_with_windows: bool, job: &Job) -> Result<String, String> {
        if !is_admin() {
            return Err("not elevated".into());
        }
        let mut command = job::quiet(paths::powershell());
        command.args(powershell_args(&task_script(exe, start_with_windows)));
        let done =
            job::output(command, Some(job), Duration::from_secs(30)).map_err(|e| e.to_string())?;
        let said = String::from_utf8_lossy(&done.stdout).trim().to_string();
        if done.status.success() {
            Ok(said)
        } else {
            let why = String::from_utf8_lossy(&done.stderr);
            Err(format!("{} {said} {}", done.status, why.trim()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn task_script_quotes_paths_with_apostrophes() {
        let exe = Path::new(r"C:\Users\Pat O'Neil\RGB Studio\RGB Studio.exe");
        let script = task_script(exe, true);
        assert!(script.starts_with("$exe = 'C:\\Users\\Pat O''Neil\\RGB Studio\\RGB Studio.exe'\n"));
        assert!(script.contains("$want = $true\n"));
        assert!(task_script(exe, false).contains("$want = $false\n"));
        // typographic quotes end a PowerShell string too
        let odd = task_script(Path::new("C:\\a\u{2019}; evil"), true);
        assert!(odd.starts_with("$exe = 'C:\\a\u{2019}\u{2019}; evil'\n"));
    }

    #[test]
    fn the_task_is_as_v111_made_it() {
        let script = task_script(Path::new(r"C:\RGB Studio.exe"), true);
        for part in [
            "-TaskName 'RGB Studio'",
            "-Argument '--minimized'",
            "-LogonType Interactive -RunLevel Highest",
            "-MultipleInstances Parallel -Priority 4",
            "$args2 = @{ TaskName = 'RGB Studio'; Action = $a;",
            "New-ScheduledTaskTrigger -AtLogOn -User $u",
        ] {
            assert!(script.contains(part), "{part}");
        }
    }

    #[test]
    fn powershell_gets_scripts_in_its_own_encoding() {
        let args = powershell_args("'é'");
        assert_eq!(
            args[..3],
            ["-NoProfile", "-NonInteractive", "-EncodedCommand"]
        );
        assert_eq!(args[3], "JwDpACcA");
    }

    #[test]
    fn show_flag_expires_after_2_minutes() {
        let t = TestDir::new();
        let flag = t.0.join("show-window.flag");
        assert!(!take_show_request(&t.0, 1_000_000));

        ask_to_show(&t.0, 1_000_000);
        assert_eq!(std::fs::read_to_string(&flag).unwrap(), "1000000");
        assert!(take_show_request(&t.0, 1_000_000 + 119_999));
        assert!(!flag.exists());
        assert!(!take_show_request(&t.0, 1_000_000 + 1)); // only once

        ask_to_show(&t.0, 1_000_000);
        assert!(!take_show_request(&t.0, 1_000_000 + 120_000));
        assert!(!flag.exists());

        std::fs::write(&flag, "junk").unwrap();
        assert!(!take_show_request(&t.0, 1_000_000));
    }

    #[test]
    fn settings_for_the_webview_are_found_in_any_case() {
        let names = [
            "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
            "webview2_additional_browser_arguments",
            "WebView2_Anything_New",
            "PATH",
            "MY_WEBVIEW2_X",
            "WEBVIEW",
            "",
        ];
        let found = webview_settings(names.iter().map(OsString::from));
        assert_eq!(found, names[..3]);
    }

    #[cfg(windows)]
    #[test]
    fn settings_for_the_webview_are_forgotten() {
        // Only this test and the function look at these.
        std::env::set_var("WebView2_Browser_Executable_Folder", "C:\\evil");
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--x");
        forget_webview_settings();
        let left = |name| std::env::var_os(name);
        assert_eq!(left("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER"), None);
        assert_eq!(left("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"), None);
        assert!(left("PATH").is_some());
    }

    #[cfg(windows)]
    #[test]
    fn admin_rights_come_from_the_token() {
        use windows::Win32::UI::Shell::IsUserAnAdmin;
        // SAFETY: takes nothing.
        assert_eq!(is_admin(), unsafe { IsUserAnAdmin() }.as_bool());
    }

    #[test]
    fn paths_are_compared_as_windows_does() {
        assert!(same_path(
            r"C:\Apps\RGB Studio.exe",
            r"c:/apps/rgb studio.EXE"
        ));
        assert!(!same_path(
            r"C:\Apps\RGB Studio.exe",
            r"C:\Apps2\RGB Studio.exe"
        ));
    }
}
