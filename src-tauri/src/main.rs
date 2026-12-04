#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Binary entry point for the Tauri shell.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    ame_compression_lib::run()
}
