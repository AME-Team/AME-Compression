//! Binary entry point for the Tauri shell.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    ame_compression_lib::run()
}
