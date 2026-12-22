//! Makes the page's rights and the Windows resources part of the program.

use std::path::Path;

fn main() {
    let key = giphy_key().unwrap_or_default();
    println!("cargo:rustc-env=GIPHY_KEY={key}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return; // only the parts without a window are built, for their tests
    }
    let manifest = tauri_build::AppManifest::new().commands(commands());
    let attributes = tauri_build::Attributes::new().app_manifest(manifest);
    if let Err(e) = tauri_build::try_build(attributes) {
        println!("cargo:error={e:#}");
        std::process::exit(1);
    }
}

/// The app's own commands. What the page may call is written down once, in the
/// capability file; anything that isn't there is refused.
fn commands() -> &'static [&'static str] {
    const FILE: &str = "capabilities/main.json";
    println!("cargo:rerun-if-changed={FILE}");
    let text = std::fs::read_to_string(FILE).expect("the capability file is missing");
    let file: serde_json::Value = serde_json::from_str(&text).expect("not JSON");
    let permissions = file["permissions"].as_array().expect("no permissions");
    let commands: Vec<&'static str> = permissions
        .iter()
        .filter_map(|p| p.as_str()?.strip_prefix("allow-"))
        .map(|name| &*name.replace('-', "_").leak())
        .collect();
    commands.leak()
}

/// Personal keys that must not be in the public repo live in local-config.json
/// (git-ignored, still built into your own builds). Settings can override them.
fn giphy_key() -> Option<String> {
    let files = ["local-config.json", "../src/local-config.json"];
    for file in files {
        println!("cargo:rerun-if-changed={file}");
    }
    let file = files.into_iter().find(|file| Path::new(file).exists())?;
    let text = std::fs::read_to_string(file).ok()?;
    let config: serde_json::Value = serde_json::from_str(&text).ok()?;
    let key = config["giphyKey"].as_str()?.trim();
    // One line of printable characters, or it would be read as something else.
    let sane = key.bytes().all(|b| b.is_ascii_graphic());
    sane.then(|| key.to_string())
}
