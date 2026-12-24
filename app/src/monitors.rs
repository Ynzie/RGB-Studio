//! The monitors, each with an id that stays the same when it is unplugged and
//! comes back.

use rgb_core::wallpapers::players::Monitor;
use std::collections::HashSet;

/// A part of the desktop, as Windows describes it.
struct Screen {
    /// Such as `\\.\DISPLAY1`. Another one may have it after a change.
    device: String,
    /// The monitor's own name in Windows, with its model and its port. Can be
    /// empty.
    interface: String,
    /// For people, the best first. Can be empty.
    names: [String; 2],
    primary: bool,
}

/// A graphics card, as Windows describes it.
struct Card {
    /// Not one that Windows only imitates, or that is in another PC.
    real: bool,
    /// The `device` of each screen that hangs on it.
    screens: Vec<String>,
}

/// Whether the screen hangs on another card than the one that saves power. None
/// if that can't be told. `cards`: the one that saves the most first.
fn on_other_card(cards: &[Card], device: &str) -> Option<bool> {
    let real: Vec<_> = cards.iter().filter(|card| card.real).collect();
    if real.len() < 2 {
        return Some(false); // there is no choice
    }
    let has = |card: &&Card| card.screens.iter().any(|screen| screen == device);
    Some(real.iter().position(has)? > 0)
}

fn monitors(screens: Vec<Screen>, cards: Option<&[Card]>) -> Vec<Monitor> {
    let mut ids = HashSet::new();
    let one = |screen: Screen| {
        let given = [&screen.interface, &screen.device];
        let given = given.into_iter().find(|id| !id.trim().is_empty());
        let given = given.cloned().unwrap_or_default();
        let mut id = given.clone();
        let mut n = 1;
        while !ids.insert(id.clone()) {
            n += 1;
            id = format!("{given}-{n}");
        }
        let names = screen.names.iter().map(|name| name.trim());
        let name = names.into_iter().find(|name| !name.is_empty());
        let name = name.unwrap_or(screen.device.trim_start_matches(r"\\.\"));
        Monitor {
            id,
            name: name.into(),
            other_card: cards.and_then(|cards| on_other_card(cards, &screen.device)),
            device: screen.device,
            primary: screen.primary,
        }
    };
    screens.into_iter().map(one).collect()
}

/// Those that are part of the desktop now. Asks Windows, so not on an async
/// thread.
#[cfg(windows)]
pub fn list() -> Vec<Monitor> {
    monitors(windows_list::screens(), windows_list::cards().as_deref())
}

#[cfg(windows)]
mod windows_list {
    use super::{Card, Screen};
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_TARGET_DEVICE_NAME,
        QDC_ONLY_ACTIVE_PATHS,
    };
    use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory6, DXGI_ADAPTER_FLAG_REMOTE,
        DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, DXGI_GPU_PREFERENCE_MINIMUM_POWER,
    };
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, DISPLAY_DEVICEW, DISPLAY_DEVICE_ACTIVE,
        DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_MIRRORING_DRIVER,
        DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICE_STATE_FLAGS,
    };
    use windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME;

    pub fn screens() -> Vec<Screen> {
        let models = models();
        let mut screens = Vec::new();
        for screen in devices(None) {
            let is = |flag: DISPLAY_DEVICE_STATE_FLAGS| screen.StateFlags.contains(flag);
            if !is(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) || is(DISPLAY_DEVICE_MIRRORING_DRIVER) {
                continue;
            }
            let device = text(&screen.DeviceName);
            // More than one if they show the same.
            let attached = devices(Some(&device));
            let active = |m: &&DISPLAY_DEVICEW| m.StateFlags.contains(DISPLAY_DEVICE_ACTIVE);
            let monitor = attached.iter().find(active).or(attached.first());
            let interface = monitor.map(|m| text(&m.DeviceID)).unwrap_or_default();
            let model = models
                .iter()
                .find(|(id, _)| id.eq_ignore_ascii_case(&interface));
            screens.push(Screen {
                names: [
                    model.map(|(_, name)| name.clone()).unwrap_or_default(),
                    monitor.map(|m| text(&m.DeviceString)).unwrap_or_default(),
                ],
                primary: is(DISPLAY_DEVICE_PRIMARY_DEVICE),
                device,
                interface,
            });
        }
        screens
    }

    /// The graphics cards, the one that saves the most power first. None if
    /// Windows doesn't tell.
    ///
    /// The player has another order: that of `EnumAdapters1`, which begins with the
    /// primary monitor's card. In it, it takes the first integrated card, or with
    /// `--high-perf` the first dedicated one. Windows takes the integrated ones for
    /// those that save power, so both agree. If all are of one kind, the player
    /// takes the same one with and without the flag.
    pub fn cards() -> Option<Vec<Card>> {
        // SAFETY: the calls only read, and what they give is freed when dropped.
        let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory1() }.ok()?;
        let mut cards = Vec::new();
        loop {
            // SAFETY: as above.
            let card = unsafe {
                factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                    cards.len() as u32,
                    DXGI_GPU_PREFERENCE_MINIMUM_POWER,
                )
            };
            match card {
                Ok(card) => cards.push(described(&card)?),
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => return Some(cards),
                Err(_) => return None,
            }
        }
    }

    fn described(card: &IDXGIAdapter1) -> Option<Card> {
        const NOT_REAL: i32 = DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0;
        // SAFETY: only reads.
        let about = unsafe { card.GetDesc1() }.ok()?;
        let screen = |n| {
            // SAFETY: only reads.
            let about = unsafe { card.EnumOutputs(n).ok()?.GetDesc() }.ok()?;
            Some(text(&about.DeviceName))
        };
        Some(Card {
            real: about.Flags & NOT_REAL as u32 == 0,
            screens: (0..).map_while(screen).collect(),
        })
    }

    fn text(wide: &[u16]) -> String {
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        String::from_utf16_lossy(&wide[..end])
    }

    /// The graphics outputs, or the monitors at one of them.
    fn devices(at: Option<&str>) -> Vec<DISPLAY_DEVICEW> {
        let at = at.map(HSTRING::from);
        let name = at.as_ref().map_or(PCWSTR::null(), |at| PCWSTR(at.as_ptr()));
        let one = |n| {
            let mut device = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: the text outlives the call, and the structure has its size
            // in it.
            let found =
                unsafe { EnumDisplayDevicesW(name, n, &mut device, EDD_GET_DEVICE_INTERFACE_NAME) };
            found.as_bool().then_some(device)
        };
        (0..).map_while(one).collect()
    }

    /// The names of the models, such as "DELL U2720Q", each with the interface
    /// name it belongs to. `EnumDisplayDevicesW` often only has "Generic PnP
    /// Monitor".
    fn models() -> Vec<(String, String)> {
        let paths = active_paths();
        let name = |path: &DISPLAYCONFIG_PATH_INFO| {
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: the pointer is to the whole structure, whose header tells
            // its kind and size.
            let error = unsafe { DisplayConfigGetDeviceInfo((&raw mut target).cast()) };
            let (id, name) = (
                text(&target.monitorDevicePath),
                text(&target.monitorFriendlyDeviceName),
            );
            (error == 0).then_some((id, name))
        };
        paths.iter().filter_map(name).collect()
    }

    /// Empty if Windows doesn't tell.
    fn active_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
        // Something may be plugged in between the two calls.
        for _ in 0..3 {
            let (mut paths, mut modes) = (0, 0);
            // SAFETY: only writes the two numbers.
            let asked = unsafe {
                GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes)
            };
            if asked.is_err() {
                break;
            }
            let mut all = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
            let mut unused = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
            // SAFETY: both numbers are the lengths of the lists.
            let done = unsafe {
                QueryDisplayConfig(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut paths,
                    all.as_mut_ptr(),
                    &mut modes,
                    unused.as_mut_ptr(),
                    None,
                )
            };
            if done.is_ok() {
                all.truncate(paths as usize);
                return all;
            }
            if done != ERROR_INSUFFICIENT_BUFFER {
                break;
            }
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(device: u32, interface: &str, names: [&str; 2]) -> Screen {
        Screen {
            device: format!(r"\\.\DISPLAY{device}"),
            interface: interface.into(),
            names: names.map(String::from),
            primary: device == 2,
        }
    }

    #[test]
    fn ids_are_never_empty_and_never_the_same() {
        const DELL: &str = r"\\?\DISPLAY#DEL40F1#5&1&0&UID256#{e6f07b5f}";
        let screens = vec![
            screen(1, DELL, ["DELL U2720Q", "Generic PnP Monitor"]),
            screen(2, "", ["", ""]),
            screen(3, DELL, ["DELL U2720Q", "Generic PnP Monitor"]),
            screen(4, DELL, ["  ", " Generic PnP Monitor "]),
        ];
        let found = monitors(screens, None);
        let ids: Vec<_> = found.iter().map(|m| m.id.as_str()).collect();
        let (second, third) = (format!("{DELL}-2"), format!("{DELL}-3"));
        assert_eq!(ids, [DELL, r"\\.\DISPLAY2", &second, &third]);
        let names: Vec<_> = found.iter().map(|m| m.name.as_str()).collect();
        let dell = "DELL U2720Q";
        assert_eq!(names, [dell, "DISPLAY2", dell, "Generic PnP Monitor"]);
        assert_eq!(found[2].device, r"\\.\DISPLAY3");
        let primary: Vec<_> = found.iter().map(|m| m.primary).collect();
        assert_eq!(primary, [false, true, false, false]);
    }

    #[test]
    fn the_card_that_a_monitor_hangs_on() {
        let card = |real, screens: &[u32]| Card {
            real,
            screens: screens.iter().map(|n| format!(r"\\.\DISPLAY{n}")).collect(),
        };
        let (real, none) = (|screens: &[u32]| card(true, screens), || card(true, &[]));
        let imitated = |screens: &[u32]| card(false, screens);
        let (saving, other, unknown) = (Some(false), Some(true), None);
        // The cards, the one that saves the most first, and what the screens 1
        // and 2 get.
        let cases = [
            ("one card", vec![real(&[1, 2])], [saving; 2]),
            (
                "one card and one that isn't real",
                vec![real(&[1, 2]), imitated(&[])],
                [saving; 2],
            ),
            (
                "one that isn't real comes first",
                vec![imitated(&[]), real(&[1, 2])],
                [saving; 2],
            ),
            ("none that is real", vec![imitated(&[1, 2])], [saving; 2]),
            (
                "both on the integrated one of two",
                vec![real(&[1, 2]), none()],
                [saving; 2],
            ),
            (
                "both on the dedicated one of two",
                vec![none(), real(&[1, 2])],
                [other; 2],
            ),
            ("one on each", vec![real(&[2]), real(&[1])], [other, saving]),
            (
                "one on each, and one that isn't real before",
                vec![imitated(&[]), real(&[2]), real(&[1])],
                [other, saving],
            ),
            (
                "an integrated and two dedicated ones",
                vec![none(), real(&[1]), real(&[2])],
                [other; 2],
            ),
            (
                "on no card, and on one that isn't real",
                vec![none(), none(), imitated(&[2])],
                [unknown; 2],
            ),
        ];
        for (what, cards, want) in cases {
            let screens = [1, 2].map(|n| screen(n, "", ["", ""]));
            let found = monitors(screens.into(), Some(&cards));
            let found: Vec<_> = found.iter().map(|m| m.other_card).collect();
            assert_eq!(found, want, "{what}");
        }
        // Windows doesn't tell.
        let found = monitors(vec![screen(1, "", ["", ""])], None);
        assert_eq!(found[0].other_card, unknown);
    }

    #[cfg(windows)]
    #[test]
    fn windows_tells_of_the_cards() {
        let begin = std::time::Instant::now();
        let cards = windows_list::cards().expect("Windows doesn't tell");
        println!("asked for {:?}", begin.elapsed());
        for card in &cards {
            println!("real: {}, with {:?}", card.real, card.screens);
        }
        assert!(!cards.is_empty(), "no card, not even an imitated one");
        // With one card there is no other.
        if cards.iter().filter(|card| card.real).count() < 2 {
            assert!(list().iter().all(|m| m.other_card == Some(false)));
        }
    }

    #[cfg(windows)]
    #[test]
    fn every_monitor_has_an_id_and_a_name() {
        let found = list();
        println!("{found:#?}");
        assert!(!found.is_empty(), "no monitor");
        for monitor in &found {
            assert!(monitor.device.starts_with(r"\\.\DISPLAY"));
            assert!(!monitor.id.trim().is_empty() && !monitor.name.trim().is_empty());
            assert_eq!(found.iter().filter(|m| m.id == monitor.id).count(), 1);
        }
        assert_eq!(found.iter().filter(|m| m.primary).count(), 1);
        assert_eq!(list(), found);
    }
}
