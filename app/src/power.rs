//! Tells when the PC wakes up or is unlocked: the lighting may be gone then. And
//! when its monitors change, for the wallpapers.

use std::cell::RefCell;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::RegisterSuspendResumeNotification;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, RegisterClassW,
    SetTimer, DEVICE_NOTIFY_WINDOW_HANDLE, MSG, PBT_APMRESUMEAUTOMATIC, WINDOW_EX_STYLE,
    WM_DISPLAYCHANGE, WM_POWERBROADCAST, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_OVERLAPPED,
    WTS_SESSION_UNLOCK,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Resumed,
    Unlocked,
    /// Comes several times for one change.
    MonitorsChanged,
}

const CLASS: PCWSTR = w!("RGB Studio power events");
/// Asks Windows once more to tell about unlocking.
const RETRY: usize = 1;
const RETRY_MS: u32 = 10_000;
/// Waking up can be reported twice.
const ONCE: Duration = Duration::from_secs(5);

struct Listener {
    tell: Box<dyn Fn(Event)>,
    resumed: Option<Instant>,
}

thread_local! {
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

/// `tell` is called on a thread of its own, for as long as the app runs.
pub fn watch(tell: impl Fn(Event) + Send + 'static) {
    thread::spawn(move || {
        LISTENER.set(Some(Listener {
            tell: Box::new(tell),
            resumed: None,
        }));
        listen()
    });
}

/// A window that is never shown. It has to be a real one: Windows doesn't send
/// these events to message-only windows.
fn listen() -> windows::core::Result<()> {
    // SAFETY: the window belongs to this thread, which lives as long as it.
    unsafe {
        let ours = HINSTANCE(GetModuleHandleW(None)?.0);
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: ours,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let style = WINDOW_EX_STYLE(0);
        let window = CreateWindowExW(
            style,
            CLASS,
            CLASS,
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(ours),
            None,
        )?;
        // PCs with modern standby tell only those who ask.
        let _ = RegisterSuspendResumeNotification(HANDLE(window.0), DEVICE_NOTIFY_WINDOW_HANDLE);
        ask_for_unlocks(window);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// Right after logon the service for this may not be up yet.
fn ask_for_unlocks(window: HWND) {
    // SAFETY: called with our own window only.
    unsafe {
        if WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION).is_ok() {
            let _ = KillTimer(Some(window), RETRY);
        } else {
            SetTimer(Some(window), RETRY, RETRY_MS, None);
        }
    }
}

extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match (message, w.0 as u32) {
        (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC) => tell(Event::Resumed),
        (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => tell(Event::Unlocked),
        (WM_DISPLAYCHANGE, _) => tell(Event::MonitorsChanged),
        (WM_TIMER, _) => ask_for_unlocks(window),
        _ => {}
    }
    // SAFETY: passes on what Windows sent.
    unsafe { DefWindowProcW(window, message, w, l) }
}

fn tell(event: Event) {
    LISTENER.with_borrow_mut(|listener| {
        let Some(listener) = listener else { return };
        if event == Event::Resumed {
            if listener.resumed.is_some_and(|at| at.elapsed() < ONCE) {
                return;
            }
            listener.resumed = Some(Instant::now());
        }
        (listener.tell)(event);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SendMessageW, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, WTS_SESSION_LOCK,
    };

    #[test]
    fn waking_unlocking_and_changed_monitors_are_told() {
        let (tell, told) = mpsc::channel();
        watch(move |event| tell.send(event).unwrap());
        let end = Instant::now() + Duration::from_secs(20);
        let window = loop {
            // SAFETY: only takes texts.
            match unsafe { FindWindowW(CLASS, None) } {
                Ok(window) => break window,
                Err(e) => assert!(Instant::now() < end, "no window: {e}"),
            }
            thread::sleep(Duration::from_millis(20));
        };
        let send = |message: u32, what: u32| {
            // SAFETY: the window is there for as long as the program runs.
            unsafe { SendMessageW(window, message, Some(WPARAM(what as usize)), None) };
        };
        send(WM_POWERBROADCAST, PBT_APMSUSPEND);
        send(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC);
        send(WM_POWERBROADCAST, PBT_APMRESUMESUSPEND);
        send(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC);
        send(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK);
        send(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK);
        send(WM_DISPLAYCHANGE, 32);
        let told: Vec<_> = told.try_iter().collect();
        assert_eq!(
            told,
            [Event::Resumed, Event::Unlocked, Event::MonitorsChanged]
        );
    }
}
