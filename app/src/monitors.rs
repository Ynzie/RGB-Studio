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
    size: (u32, u32),
}

fn monitors(screens: Vec<Screen>) -> Vec<Monitor> {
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
            device: screen.device,
            primary: screen.primary,
            size: screen.size,
        }
    };
    screens.into_iter().map(one).collect()
}

/// Those that are part of the desktop now. Asks Windows, so not on an async
/// thread.
#[cfg(windows)]
pub fn list() -> Vec<Monitor> {
    monitors(windows_list::screens())
}

#[cfg(windows)]
mod windows_list {
    use super::Screen;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_TARGET_DEVICE_NAME,
        QDC_ONLY_ACTIVE_PATHS,
    };
    use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, EnumDisplaySettingsW, DEVMODEW, DISPLAY_DEVICEW,
        DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_MIRRORING_DRIVER,
        DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICE_STATE_FLAGS, ENUM_CURRENT_SETTINGS,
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
                size: size(&device),
                device,
                interface,
            });
        }
        screens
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

    fn size(device: &str) -> (u32, u32) {
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: the text outlives the call, and the structure has its size in
        // it. If it fails, that still has zeros.
        let _ = unsafe {
            EnumDisplaySettingsW(&HSTRING::from(device), ENUM_CURRENT_SETTINGS, &mut mode)
        };
        (mode.dmPelsWidth, mode.dmPelsHeight)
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
            size: (1920, 1080),
        }
    }

    #[test]
    fn ids_are_never_empty_and_never_the_same() {
        const DELL: &str = r"\\?\DISPLAY#DEL40F1#5&1&0&UID256#{e6f07b5f}";
        let found = monitors(vec![
            screen(1, DELL, ["DELL U2720Q", "Generic PnP Monitor"]),
            screen(2, "", ["", ""]),
            screen(3, DELL, ["DELL U2720Q", "Generic PnP Monitor"]),
            screen(4, DELL, ["  ", " Generic PnP Monitor "]),
        ]);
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
            assert!(monitor.size.0 >= 320 && monitor.size.1 >= 200);
        }
        assert_eq!(found.iter().filter(|m| m.primary).count(), 1);
        assert_eq!(list(), found);
    }
}
