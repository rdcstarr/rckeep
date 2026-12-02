// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Starts the app by handing control to the library crate.
fn main() {
    rckeep_lib::run()
}
