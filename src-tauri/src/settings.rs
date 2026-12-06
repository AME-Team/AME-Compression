//! Reading and writing `settings.json`.
//!
//! The file is shared with the Flask tree (`%APPDATA%\AmeCompression\settings.json`),
//! so an unknown key written by either side has to survive the other. Anything
//! unreadable is treated as empty settings: the window then starts with its
//! defaults rather than failing to open.

use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::jobs::JobSettings;

/// Where the settings live, or `None` when the platform hides its home.
fn settings_path() -> Option<PathBuf> {
    JobSettings::default_path()
}

/// Reads the stored settings, or an empty map when they cannot be read.
fn read_settings() -> Map<String, Value> {
    let Some(path) = settings_path() else {
        return Map::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Everything stored in `settings.json`.
///
/// Never fails: a missing or broken file yields `{}`, which the window fills
/// with its own defaults.
#[tauri::command]
#[must_use]
pub fn settings_load() -> Value {
    Value::Object(read_settings())
}

/// Merges `settings` into the file, keeping every other key.
///
/// # Errors
///
/// Returns a user-facing message when the file cannot be written.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects command arguments by value"
)]
pub fn settings_save(settings: Value) -> Result<(), String> {
    let Some(path) = settings_path() else {
        return Err("設定の保存先が見つかりませんでした。".to_owned());
    };
    let mut stored = read_settings();
    if let Value::Object(incoming) = settings {
        for (key, value) in incoming {
            stored.insert(key, value);
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("設定を保存できませんでした（{error}）。"))?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(stored))
        .map_err(|error| format!("設定を保存できませんでした（{error}）。"))?;
    std::fs::write(&path, text).map_err(|error| format!("設定を保存できませんでした（{error}）。"))
}
