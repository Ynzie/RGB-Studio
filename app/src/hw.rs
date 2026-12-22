//! Detects which special (non-OpenRGB) hardware is actually plugged in, so the
//! app works on any PC: no Kraken -> no pump-ring card, no LCD tab, no Kraken
//! driver; no MonsGeek HE -> its driver isn't started.
//!
//! Uses Windows' own device list, which works regardless of which driver (HID,
//! WinUSB via Zadig, ...) the device is bound to. v1.1.1 read the same list
//! through PowerShell; asking Windows directly takes milliseconds instead of
//! seconds, so the lighting doesn't have to wait for it.
//!
//! Also reports whether the PawnIO driver is installed: OpenRGB 1.x needs it
//! for RAM and motherboard (SMBus) lighting, so a PC without it shows only
//! USB/GPU devices.

use serde_json::{json, Value};
use std::collections::HashSet;

const KRAKEN: [&str; 7] = [
    "1E71:3008",
    "1E71:3009",
    "1E71:300A",
    "1E71:300C",
    "1E71:300E",
    "1E71:3012",
    "1E71:3013",
];
const KRAKEN_BOOTLOADER: &str = "1E71:3011";
const MONSGEEK: &str = "3151:5030"; // M1 V5 HE, wired

/// None = unknown, because the detection failed. Then the app just tries.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Hardware {
    pub kraken: Option<bool>,
    pub kraken_bootloader: bool,
    pub monsgeek: Option<bool>,
    pub pawnio: Option<bool>,
}

impl Hardware {
    fn from_ids(ids: &HashSet<String>, pawnio: Option<bool>) -> Hardware {
        Hardware {
            kraken: Some(KRAKEN.iter().any(|id| ids.contains(*id))),
            kraken_bootloader: ids.contains(KRAKEN_BOOTLOADER),
            monsgeek: Some(ids.contains(MONSGEEK)),
            pawnio,
        }
    }

    /// As the page knows it.
    pub fn to_json(self) -> Value {
        json!({
            "kraken": self.kraken,
            "krakenBootloader": self.kraken_bootloader,
            "monsgeek": self.monsgeek,
            "pawnio": self.pawnio,
        })
    }

    /// Why the cooler's screen can't be used, if it isn't there.
    pub fn no_kraken(&self) -> Option<&'static str> {
        if self.kraken != Some(false) {
            None
        } else if self.kraken_bootloader {
            Some(
                "Kraken is stuck in bootloader mode: shut down, switch the PSU off for 30 s, \
                 then boot.",
            )
        } else {
            Some("No NZXT Kraken detected on this PC.")
        }
    }
}

/// Every "VID:PID" (upper case) in a list of device names such as
/// `USB\VID_1E71&PID_3012\...`.
fn usb_ids(list: &str) -> HashSet<String> {
    const SHAPE: &[u8] = b"VID_0000&PID_0000"; // 0 = any hex digit
    let fits = |part: &&[u8]| {
        part.iter().zip(SHAPE).all(|(byte, wanted)| match wanted {
            b'0' => byte.is_ascii_hexdigit(),
            _ => byte.eq_ignore_ascii_case(wanted),
        })
    };
    list.as_bytes()
        .windows(SHAPE.len())
        .filter(fits)
        .map(|part| {
            let id = [&part[4..8], b":", &part[13..]].concat();
            String::from_utf8_lossy(&id).to_ascii_uppercase()
        })
        .collect()
}

/// Asks Windows. Normally takes a few milliseconds, but it depends on a Windows
/// service, so not on an async worker.
#[cfg(windows)]
pub fn detect() -> Result<Hardware, String> {
    Ok(Hardware::from_ids(
        &usb_ids(&connected_devices()?),
        Some(pawnio_installed()),
    ))
}

/// The names of all devices that are connected now, each followed by a NUL.
#[cfg(windows)]
fn connected_devices() -> Result<String, String> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW, CM_GETIDLIST_FILTER_PRESENT,
        CR_BUFFER_SMALL, CR_SUCCESS,
    };
    let failed = |what| format!("Windows' device list: error {what:?}");
    loop {
        let mut length = 0;
        // SAFETY: writes the length only.
        let done =
            unsafe { CM_Get_Device_ID_List_SizeW(&mut length, None, CM_GETIDLIST_FILTER_PRESENT) };
        if done != CR_SUCCESS {
            return Err(failed(done));
        }
        let mut list = vec![0u16; length as usize];
        // SAFETY: the buffer's length is passed along.
        let done = unsafe { CM_Get_Device_ID_ListW(None, &mut list, CM_GETIDLIST_FILTER_PRESENT) };
        match done {
            // Every PC has devices, so an empty list is no answer.
            CR_SUCCESS if list.len() < 2 => return Err("Windows lists no devices".into()),
            CR_SUCCESS => return Ok(String::from_utf16_lossy(&list)),
            CR_BUFFER_SMALL => {} // something was plugged in just now
            done => return Err(failed(done)),
        }
    }
}

#[cfg(windows)]
fn pawnio_installed() -> bool {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };
    let exists = |path: PCWSTR| {
        let mut key = HKEY::default();
        // SAFETY: the key is closed again if it was opened.
        unsafe {
            let opened = RegOpenKeyExW(HKEY_LOCAL_MACHINE, path, None, KEY_READ, &mut key);
            if opened.is_ok() {
                let _ = RegCloseKey(key);
            }
            opened.is_ok()
        }
    };
    exists(w!(r"SYSTEM\CurrentControlSet\Services\PawnIO"))
        || exists(w!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO"
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LIST: &str = "ROOT\\SYSTEM\\0000\0USB\\VID_1E71&PID_3012\\5&2A\0\
        USB\\VID_1E71&PID_3012&MI_00\\6&1\0HID\\vid_3151&pid_5030&MI_02\\7&3\0\
        USB\\ROOT_HUB30\\4&1\0USB\\VID_12&PID_3\\1\0";

    #[test]
    fn usb_ids_parsed() {
        let ids = usb_ids(LIST);
        let mut ids: Vec<_> = ids.iter().map(String::as_str).collect();
        ids.sort();
        assert_eq!(ids, ["1E71:3012", "3151:5030"]);
        assert!(usb_ids("").is_empty());
        assert!(usb_ids("VID_1E71&PID_30é2").is_empty());
    }

    #[test]
    fn hardware_from_the_device_list() {
        let found = Hardware::from_ids(&usb_ids(LIST), Some(true));
        assert_eq!(
            found.to_json(),
            json!({"kraken": true, "krakenBootloader": false, "monsgeek": true, "pawnio": true})
        );
        let stuck = Hardware::from_ids(&usb_ids("USB\\VID_1E71&PID_3011\\1"), Some(false));
        assert_eq!(
            stuck.to_json(),
            json!({"kraken": false, "krakenBootloader": true, "monsgeek": false, "pawnio": false})
        );
        assert_eq!(
            Hardware::default().to_json(),
            json!({"kraken": null, "krakenBootloader": false, "monsgeek": null, "pawnio": null})
        );
    }

    #[test]
    fn why_there_is_no_kraken() {
        let mut hw = Hardware::default();
        assert_eq!(hw.no_kraken(), None); // unknown counts as present
        hw.kraken = Some(false);
        assert_eq!(hw.no_kraken(), Some("No NZXT Kraken detected on this PC."));
        hw.kraken_bootloader = true;
        assert!(hw.no_kraken().unwrap().contains("bootloader"));
        hw.kraken = Some(true);
        assert_eq!(hw.no_kraken(), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_lists_its_devices() {
        match connected_devices() {
            Ok(list) => {
                assert!(list.contains('\\'), "{list:?}");
                let found = detect().unwrap();
                assert!(found.kraken.is_some() && found.pawnio.is_some());
            }
            // Wine has no such list.
            Err(e) => assert_eq!(e, "Windows lists no devices"),
        }
    }
}
