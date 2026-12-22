//! Mouse buttons that open an app or website: the button sends a spare hotkey
//! (Ctrl+Alt+F13...), and RGB Studio, running in the tray, catches it.

use serde_json::{json, Map, Value};
use std::path::Path;

/// Something a mouse button opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub name: String,
    pub target: String,
}

impl Action {
    fn from_saved(saved: &Value) -> Action {
        let text = |key: &str| saved[key].as_str().unwrap_or("").to_string();
        Action {
            name: text("name"),
            target: text("target"),
        }
    }
}

fn saved(settings: &Map<String, Value>) -> &[Value] {
    let actions = settings.get("periphActions").and_then(Value::as_array);
    actions.map_or(&[], Vec::as_slice)
}

/// The keys as Windows hotkeys are written here. F13 to F24 only: those are on
/// no keyboard, so no other app loses a key. `hotkey` is what the mouse stores:
/// `key` is a USB key code, `mod` has a bit for each modifier.
pub fn accelerator(hotkey: &Value) -> Option<String> {
    let key = hotkey["key"]
        .as_u64()
        .filter(|k| (0x68..=0x73).contains(k))?;
    let modifiers = hotkey["mod"].as_u64().unwrap_or(0);
    let mut keys: Vec<String> = ["Control", "Shift", "Alt", "Super"]
        .iter()
        .enumerate()
        .filter(|(bit, _)| modifiers & (1 << bit) != 0)
        .map(|(_, name)| name.to_string())
        .collect();
    keys.push(format!("F{}", 13 + key - 0x68));
    Some(keys.join("+"))
}

/// A path or a web address only - nothing that explorer.exe would read as a
/// switch.
fn may_open(target: &str) -> bool {
    let start = target.trim_start_matches([' ', '\t', '"', ',']);
    !start.is_empty() && !start.starts_with(['/', '-']) && !target.contains('\0')
}

/// The saved actions that have a hotkey, with its keys.
pub fn with_hotkeys(settings: &Map<String, Value>) -> Vec<(String, Action)> {
    saved(settings)
        .iter()
        .filter_map(|a| Some((accelerator(&a["hotkey"])?, Action::from_saved(a))))
        .filter(|(_, action)| may_open(&action.target))
        .collect()
}

/// The saved action the page means. Only its id counts, so the page can't make
/// up something to open.
pub fn by_id(settings: &Map<String, Value>, asked: &Value) -> Option<Action> {
    let id = asked.get("id").filter(|id| !id.is_null())?;
    let found = saved(settings).iter().find(|a| a.get("id") == Some(id))?;
    Some(Action::from_saved(found))
}

/// Opens it through explorer.exe, so that it runs as the normal user, not with
/// RGB Studio's admin rights. Nothing happens if the target isn't one to open.
#[cfg(windows)]
pub fn open(action: &Action) -> std::io::Result<()> {
    if may_open(&action.target) {
        explore(&action.target)?;
    }
    Ok(())
}

/// explorer.exe with one argument. It isn't in our job object: what it opens
/// has to outlive the app.
#[cfg(windows)]
pub fn explore(target: impl AsRef<std::ffi::OsStr>) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    Command::new(crate::paths::windows().join("explorer.exe"))
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Other apps whose hotkeys a mouse button can press. Read each time, so the
/// button always matches what the app is set to.
pub fn integrations(roaming: &Path, local: &Path) -> Value {
    let defaults = json!({"clip": "F8", "clip_alt": "", "long_recording": "Alt+F7",
        "bookmark": "F9", "screenshot": "F7"});
    let file = roaming.join("ClipVault").join("settings.json");
    let read = std::fs::read(file).ok();
    let saved = read.and_then(|text| serde_json::from_slice::<Value>(&text).ok());
    if let Some(saved) = saved {
        let mut hotkeys = defaults;
        if let (Some(all), Some(own)) = (hotkeys.as_object_mut(), saved["hotkeys"].as_object()) {
            all.extend(own.clone());
        }
        return json!({"clipvault": {"hotkeys": hotkeys}});
    }
    // Installed but never changed a setting: ClipVault's defaults.
    let installed = local
        .join("Programs")
        .join("ClipVault")
        .join("ClipVault.exe");
    let built = Path::new(r"F:\ClipVault\dist\ClipVault\ClipVault.exe");
    if built.exists() || installed.exists() {
        return json!({"clipvault": {"hotkeys": defaults, "defaults": true}});
    }
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use serde_json::json;

    #[test]
    fn accelerator_for_f13_to_f24_only() {
        let keys = |key: u64, modifiers: u64| accelerator(&json!({"key": key, "mod": modifiers}));
        assert_eq!(keys(0x68, 0), Some("F13".into()));
        assert_eq!(keys(0x73, 0), Some("F24".into()));
        assert_eq!(keys(0x68, 5), Some("Control+Alt+F13".into()));
        assert_eq!(keys(0x69, 15), Some("Control+Shift+Alt+Super+F14".into()));
        assert_eq!(keys(0x67, 0), None);
        assert_eq!(keys(0x74, 0), None);
        assert_eq!(keys(0x04, 5), None); // Ctrl+Alt+A belongs to other apps
        assert_eq!(accelerator(&json!({"key": 0x68})), Some("F13".into()));
        for odd in [json!(null), json!({}), json!({"key": "F13"}), json!(7)] {
            assert_eq!(accelerator(&odd), None, "{odd}");
        }
    }

    #[test]
    fn action_targets_reject_switches() {
        for good in [
            r"C:\Games\Some Game\game.exe",
            "https://example.com/?a=/b",
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\App.lnk",
        ] {
            assert!(may_open(good), "{good}");
        }
        for bad in [
            "",
            "   ",
            "/select,C:\\",
            "-x",
            " /e",
            "\"/root,x\"",
            ",/n",
            "C:\\a\0b",
        ] {
            assert!(!may_open(bad), "{bad:?}");
        }
    }

    fn settings() -> Map<String, Value> {
        let saved = json!({"periphActions": [
            {"id": "a1", "name": "Game", "target": "C:\\game.exe", "hotkey": {"key": 0x68, "mod": 5}},
            {"id": "a2", "name": "Bad", "target": "/select,C:\\", "hotkey": {"key": 0x69, "mod": 5}},
            {"id": "a3", "name": "No key", "target": "https://example.com"},
            null,
            {"id": "a4", "name": "No target", "hotkey": {"key": 0x6a, "mod": 5}},
        ]});
        saved.as_object().unwrap().clone()
    }

    #[test]
    fn run_action_only_runs_saved_ids() {
        let settings = settings();
        let game = Action {
            name: "Game".into(),
            target: "C:\\game.exe".into(),
        };
        assert_eq!(by_id(&settings, &json!({"id": "a1"})), Some(game.clone()));
        // What the page says about the action doesn't count.
        let forged = json!({"id": "a1", "target": "C:\\evil.exe"});
        assert_eq!(by_id(&settings, &forged), Some(game));
        for unknown in [
            json!({"id": "a9"}),
            json!({"target": "C:\\evil.exe"}),
            json!({"id": null}),
            json!("a1"),
            json!(null),
        ] {
            assert_eq!(by_id(&settings, &unknown), None, "{unknown}");
        }
        assert_eq!(by_id(&Map::new(), &json!({"id": "a1"})), None);
    }

    #[test]
    fn only_actions_with_a_key_and_a_target_get_a_hotkey() {
        let keys: Vec<_> = with_hotkeys(&settings())
            .into_iter()
            .map(|(keys, action)| (keys, action.name))
            .collect();
        assert_eq!(keys, [("Control+Alt+F13".to_string(), "Game".to_string())]);
        assert!(with_hotkeys(&Map::new()).is_empty());
    }

    #[test]
    fn clipvault_hotkeys() {
        let t = TestDir::new();
        let (roaming, local) = (t.0.join("Roaming"), t.0.join("Local"));
        assert_eq!(integrations(&roaming, &local), json!({}));
        // installed, never changed a setting
        t.file("Local/Programs/ClipVault/ClipVault.exe");
        let found = integrations(&roaming, &local);
        assert_eq!(found["clipvault"]["hotkeys"]["clip"], "F8");
        assert_eq!(found["clipvault"]["defaults"], true);
        // its own settings go over the defaults
        let file = t.file("Roaming/ClipVault/settings.json");
        std::fs::write(&file, r#"{"hotkeys": {"clip": "Ctrl+F1"}}"#).unwrap();
        let found = integrations(&roaming, &local);
        assert_eq!(found["clipvault"]["hotkeys"]["clip"], "Ctrl+F1");
        assert_eq!(found["clipvault"]["hotkeys"]["bookmark"], "F9");
        assert_eq!(found["clipvault"].get("defaults"), None);
    }
}
