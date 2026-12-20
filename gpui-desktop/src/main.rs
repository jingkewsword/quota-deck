#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(any(windows, test))]
mod chart_parity;
#[cfg(any(windows, test))]
mod credit_view;
#[cfg(any(windows, test))]
mod early_reset;
#[cfg(any(windows, test))]
mod widget_layout;
#[cfg(any(windows, test))]
mod curve;
#[cfg(windows)]
mod interaction_model;
#[cfg(any(windows, test))]
mod history_model;
#[cfg(windows)]
mod chart_view;
#[cfg(any(windows, test))]
mod forecast;
#[cfg(any(windows, test))]
mod model;
#[cfg(any(windows, test))]
mod rate_model;
#[cfg(any(windows, test))]
mod status_model;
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
