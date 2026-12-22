//! Where the window was, for when it is made again after its page was unloaded.
//! All of it in pixels as Windows counts them, across all screens.

/// Height of the page's title bar, at 100% scaling.
const TITLE_BAR: f64 = 36.0;
/// This much of it has to be on a screen, to get hold of the window.
const REACHABLE: f64 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// Width and height of what both have in common.
    fn shared(&self, other: &Rect) -> (i32, i32) {
        let common = |a: i32, a_size: i32, b: i32, b_size: i32| {
            let end = a.saturating_add(a_size).min(b.saturating_add(b_size));
            end.saturating_sub(a.max(b)).max(0)
        };
        (
            common(self.x, self.width, other.x, other.width),
            common(self.y, self.height, other.y, other.height),
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Screen {
    /// Without the taskbar.
    pub work: Rect,
    /// 1.5 = 150%
    pub scale: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// While it isn't maximized.
    pub rect: Rect,
    /// The scaling of the screen it was on.
    pub scale: f64,
    pub maximized: bool,
}

impl Bounds {
    /// Where to put the window on the screens there are now, the main one
    /// first. That is where it was, unless it can't be reached there any more
    /// or the scaling has changed. None if there is nothing to go by.
    pub fn place(&self, screens: &[Screen]) -> Option<Rect> {
        let Bounds { rect, scale, .. } = *self;
        if rect.width <= 0 || rect.height <= 0 || scale <= 0.0 {
            return None;
        }
        let area = |screen: &&Screen| {
            let (width, height) = rect.shared(&screen.work);
            i64::from(width) * i64::from(height)
        };
        // The one that shows most of it counts, as for Windows.
        let home = screens.iter().filter(|s| area(s) > 0).max_by_key(area);
        let screen = home.or(screens.first())?;

        let title_bar = Rect {
            height: (TITLE_BAR * scale) as i32,
            ..rect
        };
        let enough = (REACHABLE * scale).min(f64::from(rect.width)) as i32;
        let reachable = screens.iter().any(|screen| {
            let (width, height) = title_bar.shared(&screen.work);
            width >= enough && height * 2 >= title_bar.height
        });
        if reachable && screen.scale == scale {
            return Some(rect);
        }

        let work = screen.work;
        let scaled = |size: i32| (f64::from(size) * screen.scale / scale).round() as i32;
        let width = scaled(rect.width).min(work.width);
        let height = scaled(rect.height).min(work.height);
        let (right, bottom) = (work.width - width, work.height - height);
        Some(if reachable {
            let x = rect.x.min(work.x + right).max(work.x);
            let y = rect.y.min(work.y + bottom).max(work.y);
            Rect::new(x, y, width, height)
        } else {
            Rect::new(work.x + right / 2, work.y + bottom / 2, width, height)
        })
    }
}

#[cfg(windows)]
pub use window::{of, put};

#[cfg(windows)]
mod window {
    use super::{Bounds, Rect};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, GetWindowRect, IsIconic, IsZoomed, SetWindowPos, ShowWindow,
        SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWMAXIMIZED, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
    };

    /// Where a window is, also while it is hidden, maximized or minimized.
    pub fn of(window: HWND) -> Option<Bounds> {
        let (rect, maximized, dpi);
        // SAFETY: only reads, into structures of the right size. A window that
        // is gone makes these calls fail.
        unsafe {
            let minimized = IsIconic(window).as_bool();
            let zoomed = IsZoomed(window).as_bool();
            let mut bounds = RECT::default();
            if minimized || zoomed {
                let mut placement = WINDOWPLACEMENT {
                    length: size_of::<WINDOWPLACEMENT>() as u32,
                    ..Default::default()
                };
                GetWindowPlacement(window, &mut placement).ok()?;
                maximized = zoomed || placement.flags.contains(WPF_RESTORETOMAXIMIZED);
                // Counted from where the taskbar leaves room, not from the
                // screen's corner.
                let mut monitor = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let on = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
                GetMonitorInfoW(on, &mut monitor).ok().ok()?;
                bounds = placement.rcNormalPosition;
                let x = monitor.rcWork.left - monitor.rcMonitor.left;
                let y = monitor.rcWork.top - monitor.rcMonitor.top;
                bounds.left += x;
                bounds.right += x;
                bounds.top += y;
                bounds.bottom += y;
            } else {
                GetWindowRect(window, &mut bounds).ok()?;
                maximized = false;
            }
            rect = Rect::new(
                bounds.left,
                bounds.top,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
            );
            dpi = GetDpiForWindow(window);
        }
        (dpi > 0).then(|| Bounds {
            rect,
            scale: f64::from(dpi) / 96.0,
            maximized,
        })
    }

    /// Moves and sizes a window that isn't maximized, and then maximizes it if
    /// it is to be. That shows it too. On the window's own thread only.
    pub fn put(window: HWND, rect: Rect, maximized: bool) -> windows::core::Result<()> {
        let Rect {
            x,
            y,
            width,
            height,
        } = rect;
        // Twice: on its way to a screen with another scaling the window changes
        // its size by itself.
        for _ in 0..2 {
            let how = SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: takes numbers only.
            unsafe { SetWindowPos(window, None, x, y, width, height, how) }?;
        }
        if maximized {
            // Not left to tao: it only marks a hidden window as maximized, and
            // Windows then forgets the place it was just given. tao notices
            // what is done here by itself.
            // SAFETY: takes a number only.
            let _ = unsafe { ShowWindow(window, SW_SHOWMAXIMIZED) };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: Screen = Screen {
        work: Rect::new(0, 0, 1920, 1040),
        scale: 1.0,
    };
    const LEFT: Screen = Screen {
        work: Rect::new(-2560, 0, 2560, 1400),
        scale: 1.5,
    };

    fn at(rect: Rect, scale: f64) -> Bounds {
        Bounds {
            rect,
            scale,
            maximized: false,
        }
    }

    #[test]
    fn comes_back_where_it_was() {
        for rect in [
            Rect::new(100, 50, 1296, 828),
            Rect::new(-8, 0, 976, 1048), // snapped to the left, with its border
            Rect::new(1700, 900, 1296, 828), // most of it beyond the edge
            Rect::new(-1000, 40, 1296, 828),
            Rect::new(0, 0, 3000, 2000), // larger than the screen, as the user made it
        ] {
            assert_eq!(at(rect, 1.0).place(&[FULL_HD]), Some(rect), "{rect:?}");
        }
        let on_left = Rect::new(-2000, 100, 1900, 1200);
        assert_eq!(at(on_left, 1.5).place(&[FULL_HD, LEFT]), Some(on_left));
    }

    #[test]
    fn centred_when_its_screen_is_gone() {
        // The size on the screen stays, at the scale of the first one.
        let on_left = Rect::new(-2000, 100, 1800, 1200);
        assert_eq!(
            at(on_left, 1.5).place(&[FULL_HD]),
            Some(Rect::new(360, 120, 1200, 800))
        );
        // Not larger than the screen.
        let huge = Rect::new(-2500, 0, 2560, 1400);
        assert_eq!(at(huge, 1.0).place(&[FULL_HD]), Some(FULL_HD.work));
    }

    #[test]
    fn centred_when_its_title_bar_is_out_of_reach() {
        for rect in [
            Rect::new(1900, 100, 1200, 800),
            Rect::new(-1180, 100, 1200, 800),
            Rect::new(100, -400, 1200, 800),
            Rect::new(100, 1035, 1200, 800),
        ] {
            assert_eq!(
                at(rect, 1.0).place(&[FULL_HD]),
                Some(Rect::new(360, 120, 1200, 800)),
                "{rect:?}"
            );
        }
    }

    #[test]
    fn keeps_its_apparent_size_when_the_scaling_changed() {
        let scaled = Screen {
            scale: 1.25,
            ..FULL_HD
        };
        assert_eq!(
            at(Rect::new(100, 50, 1000, 600), 1.0).place(&[scaled]),
            Some(Rect::new(100, 50, 1250, 750))
        );
        // Grown out of the screen: moved and cut so that all of it shows.
        assert_eq!(
            at(Rect::new(900, 400, 1600, 600), 1.0).place(&[scaled]),
            Some(Rect::new(0, 290, 1920, 750))
        );
    }

    #[test]
    fn nothing_to_go_by() {
        let rect = Rect::new(100, 50, 1200, 800);
        assert_eq!(at(rect, 1.0).place(&[]), None);
        assert_eq!(at(Rect::new(0, 0, 0, 0), 1.0).place(&[FULL_HD]), None);
        assert_eq!(at(rect, 0.0).place(&[FULL_HD]), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_window_is_remembered_in_every_state() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, ShowWindow, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE,
            SW_RESTORE, SW_SHOW, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
        };
        let rect = Rect::new(120, 90, 700, 500);
        // SAFETY: the window is this thread's own, and used only while it is
        // there.
        unsafe {
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                300,
                200,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            put(window, rect, false).unwrap();
            let expect = |maximized| {
                let _ = ShowWindow(window, SW_HIDE);
                let found = of(window).unwrap();
                assert_eq!((found.rect, found.maximized), (rect, maximized));
            };
            expect(false);
            let _ = ShowWindow(window, SW_SHOW);
            let _ = ShowWindow(window, SW_MINIMIZE);
            expect(false);
            let _ = ShowWindow(window, SW_RESTORE);
            let _ = ShowWindow(window, SW_MAXIMIZE);
            expect(true);
            let _ = ShowWindow(window, SW_SHOW);
            let _ = ShowWindow(window, SW_MINIMIZE);
            expect(true);
            DestroyWindow(window).unwrap();
            assert_eq!(of(window), None);
        }
    }

    /// As the app does it: a hidden window like the app's is put back, shown,
    /// remembered and destroyed.
    #[cfg(windows)]
    #[test]
    fn a_window_that_is_made_again_is_as_it_was() {
        use std::time::{Duration, Instant};
        use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
        use tao::platform::run_return::EventLoopExtRunReturn;
        use tao::platform::windows::{
            EventLoopBuilderExtWindows, WindowBuilderExtWindows, WindowExtWindows,
        };
        use tao::window::WindowBuilder;
        use windows::Win32::Foundation::{HWND, RECT};
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible, IsZoomed};

        fn settle(events: &mut EventLoop<()>) {
            let end = Instant::now() + Duration::from_millis(300);
            events.run_return(|_, _, flow| {
                *flow = if Instant::now() < end {
                    ControlFlow::WaitUntil(end)
                } else {
                    ControlFlow::Exit
                };
            });
        }
        fn on_screen(window: HWND) -> Rect {
            let mut found = RECT::default();
            // SAFETY: only writes into the structure.
            unsafe { GetWindowRect(window, &mut found) }.unwrap();
            let RECT {
                left,
                top,
                right,
                bottom,
            } = found;
            Rect::new(left, top, right - left, bottom - top)
        }
        // It covers the room there is, and at most its border is beyond it.
        fn fills_the_screen(window: HWND) -> bool {
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: only writes into the structure.
            unsafe {
                let on = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
                GetMonitorInfoW(on, &mut monitor).unwrap();
            }
            let (work, is) = (monitor.rcWork, on_screen(window));
            let beyond = [
                work.left - is.x,
                work.top - is.y,
                is.x + is.width - work.right,
                is.y + is.height - work.bottom,
            ];
            beyond.iter().all(|border| (0..=16).contains(border))
        }

        let mut events = EventLoopBuilder::new().with_any_thread(true).build();
        let rect = Rect::new(100, 60, 600, 400);
        for maximized in [false, true] {
            let mut last = Bounds {
                rect,
                scale: 1.0,
                maximized,
            };
            for round in 1..=2 {
                let case = format!("maximized: {maximized}, round {round}");
                let window = WindowBuilder::new()
                    .with_decorations(false)
                    .with_undecorated_shadow(true)
                    .with_visible(false)
                    .build(&events)
                    .unwrap();
                let handle = HWND(window.hwnd() as _);
                settle(&mut events);

                put(handle, last.rect, last.maximized).unwrap();
                window.set_visible(true);
                settle(&mut events);
                // SAFETY: only asks.
                unsafe {
                    assert!(IsWindowVisible(handle).as_bool(), "{case}");
                    assert_eq!(IsZoomed(handle).as_bool(), maximized, "{case}");
                }
                assert_eq!(window.is_maximized(), maximized, "{case}");
                if maximized {
                    assert!(fills_the_screen(handle), "{case}: {:?}", on_screen(handle));
                }

                window.set_visible(false);
                settle(&mut events);
                last = of(handle).unwrap();
                assert_eq!((last.rect, last.maximized), (rect, maximized), "{case}");

                window.set_visible(true);
                window.set_maximized(false);
                settle(&mut events);
                assert!(!window.is_maximized(), "{case}");
                assert_eq!(on_screen(handle), rect, "{case}");
                drop(window);
                settle(&mut events);
            }
        }
    }
}
