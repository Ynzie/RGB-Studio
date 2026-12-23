//! What the page may call is listed in the capability file, and the commands
//! themselves are in commands.rs. A name that is only in one of the two places
//! would fail at run time, on Windows only.

use serde_json::Value;
use std::collections::BTreeSet;

const COMMANDS: &str = include_str!("../src/commands.rs");

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let text = text.split_once(start).unwrap().1;
    text.split_once(end).unwrap().0
}

fn names(list: &str) -> BTreeSet<String> {
    let name = |c: char| c.is_ascii_lowercase() || c == '_';
    list.split(|c| !name(c))
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

fn capability() -> Value {
    serde_json::from_str(include_str!("../capabilities/main.json")).unwrap()
}

#[test]
fn the_page_may_call_every_command_there_is_and_no_other() {
    let mut there = names(between(COMMANDS, "generate_handler![", "]"));
    there.extend(names(between(COMMANDS, "IN_ORDER: [&str; 5] = [", "]")));

    let file = capability();
    let allowed: BTreeSet<String> = file["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.as_str().unwrap().strip_prefix("allow-"))
        .map(|name| name.replace('-', "_"))
        .collect();
    assert_eq!(allowed, there);
}

#[test]
fn every_old_channel_has_its_command() {
    let allowed = capability()["permissions"].to_string();
    for channel in [
        "openrgb:connect",
        "openrgb:refresh",
        "effects:list",
        "device:setState",
        "device:resizeZone",
        "zones:autoSet",
        "zone:setFormat",
        "device:applyAll",
        "sensors:get",
        "hw:get",
        "app:openPawnio",
        "periph:scan",
        "periph:saveMouse",
        "periph:restoreMouse",
        "periph:liveDpi",
        "periph:integrations",
        "periph:kbScan",
        "periph:kbSave",
        "periph:kbRestore",
        "periph:pickApp",
        "periph:runAction",
        "app:info",
        "update:status",
        "update:check",
        "update:install",
        "app:titlebar",
        "app:openLogs",
        "settings:get",
        "settings:set",
        "giphy:download",
        "profiles:load",
        "profiles:save",
        "profiles:apply",
        "lcd:init",
        "lcd:status",
        "lcd:liquid",
        "lcd:brightness",
        "lcd:orientation",
        "lcd:pickImage",
        "lcd:gif",
        "lcd:image",
        "lcd:pushFrame",
        "lcd:ring",
        "lcd:info",
    ] {
        let mut permission = String::from("\"allow-");
        for c in channel.chars() {
            match c {
                ':' => permission.push('-'),
                'A'..='Z' => permission.extend(['-', c.to_ascii_lowercase()]),
                c => permission.push(c),
            }
        }
        permission.push('"');
        assert!(allowed.contains(&permission), "{channel}");
    }
}

#[test]
fn only_the_bundled_page_in_the_main_window_has_rights() {
    let file = capability();
    assert_eq!(file["windows"], serde_json::json!(["main"]));
    assert_eq!(file.get("remote"), None);
    assert_eq!(file.get("webviews"), None);

    let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let security = &config["app"]["security"];
    assert_eq!(security["capabilities"], serde_json::json!(["main"]));
    // Files are allowed one by one while the app runs.
    assert_eq!(security["assetProtocol"]["scope"], serde_json::json!([]));
}

#[test]
fn the_page_may_only_load_pictures_from_steam() {
    let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let policy = config["app"]["security"]["csp"].as_str().unwrap();
    for host in rgb_core::wallpapers::workshop::PICTURE_HOSTS {
        let address = format!("https://{host}");
        let allowing = policy.split(';').filter(|rule| rule.contains(host));
        let rules: Vec<_> = allowing.collect();
        assert_eq!(rules.len(), 1, "{host}");
        let mut rule = rules[0].split_whitespace();
        assert_eq!(rule.next(), Some("img-src"));
        assert!(rule.any(|source| source == address), "{host}");
    }
    for asked_by_the_app in ["steamcommunity.com", "steampowered.com"] {
        assert!(!policy.contains(asked_by_the_app));
    }
}
