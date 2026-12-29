#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() {
    rustify::desktop_main();
}

#[cfg(target_os = "android")]
fn main() {}
