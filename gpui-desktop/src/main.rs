#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#[cfg(any(windows, test))]
mod chart_parity;
#[cfg(any(windows, test))]
mod forecast;
#[cfg(any(windows, test))]
mod model;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod windows_shell;
#[cfg(windows)]
fn main() {
    native::run();
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Quota Deck GPUI currently targets Windows.");
}
